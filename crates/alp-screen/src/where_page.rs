// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Where page (owner decision 2026-11-29; the 0.2.7 web page `where()`):
//! running from the USB stick, choose the disk that keeps the archive.
//!
//! - The archive is the folder `ALPArchive` on the disk's own file system
//!   (exFAT, NTFS or ext4): nothing on the disk is erased (alpd's
//!   `archive/create`). Without encryption the files stay normal files, so
//!   the disk opens on any computer after shutdown.
//! - With encryption the same folder is encrypted; or the person may erase
//!   whole disks for a protected pool (one disk, or a mirror of two), which
//!   opens the install pages' disk list (`open_pool`, wired in main.rs).
//! - The list is asked again every few seconds, so a disk plugged in later
//!   shows up by itself. A disk that cannot be used is greyed out with
//!   alpd's reason; one under 8 GB gets the small-disk warning.
//!
//! In the first setup, alpd's state says when this page shows
//! ([`setup::Step::Where`]); the folder's progress then shows on the setup
//! pool page. From Settings > Disk it opens by itself and goes back to
//! Settings once the archive is being made.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use alp_screen::api::{ApiError, Client};
use alp_screen::i18n::Texts;
use alp_screen::model::home::{room_photos, size};
use alp_screen::model::place::{self, Place};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::Msg;
use crate::style::{self, Tone};

/// The stack page's name.
pub const PAGE: &str = "where";
/// The first-start step shown ("Step 7 of 9": the archive's step).
const STEP: usize = 7;
/// How often the list is asked again while the page shows.
const SCAN: Duration = Duration::from_secs(4);

/// Opens the pool's disk list; `true` when opened from Settings.
pub type PoolHook = Box<dyn Fn(bool)>;

/// The answer on this page before the password is sent (owner's 0.2.87
/// order: password, then this page, then "encrypt or keep open"; the
/// screen holds the typed password until then, setup.rs).
#[derive(Debug, Clone, PartialEq)]
pub enum Pick {
    /// The `ALPArchive` folder on this partition (nothing erased).
    /// With the words the "Ready to set up" page shows for it.
    Folder(String, String),
    /// "Use the whole disk only for ALPArchive": always encrypted, the
    /// encrypt question is skipped; the disks are erased only after the
    /// install pages' own confirm.
    Pool,
    /// "Later": no backup disk yet.
    Later,
    /// Installed system, first start (ADR 0032): the photos disks picked
    /// and confirmed on the install pages; prepared right after the
    /// password is sent.
    Disks(crate::install::DisksPick),
}

/// What the page says to setup.rs in its first-start, before-password
/// form: a pick, or `None` for Back (to the password page).
pub type PickHook = Box<dyn Fn(Option<Pick>)>;

/// Told whether the answer picked before the password was applied.
pub type AppliedHook = Box<dyn Fn(bool)>;

pub enum WhereMsg {
    Places(Result<Value, ApiError>),
    Created(Result<Value, ApiError>),
    Skipped(Result<Value, ApiError>),
}

pub struct WhereUi {
    texts: Rc<Texts>,
    client: Arc<Client>,
    tx: mpsc::Sender<Msg>,
    stack: gtk4::Stack,
    list: gtk4::ListBox,
    /// Usable rows and their radio buttons, by partition UUID.
    picks: RefCell<Vec<(String, gtk4::CheckButton)>>,
    places: RefCell<Vec<Place>>,
    /// The list last drawn; `None` until one is drawn on this visit (an
    /// empty list must still replace "Looking…" or an error).
    sig: RefCell<Option<String>>,
    looking: style::Note,
    plain_note: style::Note,
    confirm: style::Note,
    note: style::Note,
    create: gtk4::Button,
    pool_box: gtk4::Box,
    /// "Use the whole disk" and why it is greyed without a password.
    pool_btn: gtk4::Button,
    pool_reason: style::Note,
    later: gtk4::Button,
    back: gtk4::Button,
    /// Opened from Settings, not by the first setup.
    standalone: Cell<bool>,
    /// A call is out (asking for the list does not redraw meanwhile).
    busy: Cell<bool>,
    /// Encryption was chosen: the folder is encrypted and the pool is
    /// offered.
    locked: Cell<bool>,
    /// Running from the USB stick (`hardware.on_stick`).
    on_stick: Cell<bool>,
    skipped: RefCell<Vec<String>>,
    /// The ALP password typed in the setup's password step (encrypted
    /// levels only): sent once with the new archive, so it can be opened
    /// again with that password from another stick (ADR 0016 level 3).
    setup_pw: Rc<RefCell<Option<Zeroizing<String>>>>,
    /// Opens the install pages' disk list for a protected pool.
    pub open_pool: RefCell<Option<PoolHook>>,
    /// The first setup before the password is sent: the page only asks,
    /// setup.rs makes the archive afterwards ([`Pick`]).
    pre: Cell<bool>,
    /// Gets the answer in that form (wired in main.rs).
    pub on_pick: RefCell<Option<PickHook>>,
    /// The answer picked before the password is being applied
    /// ([`Self::create_picked`], [`Self::skip_picked`]).
    applying: Cell<bool>,
    /// Told whether that worked (wired in main.rs to setup.rs, which
    /// shows "please wait" until then).
    pub on_applied: RefCell<Option<AppliedHook>>,
    /// Back to Settings (opened from there).
    pub on_done: RefCell<Option<Box<dyn Fn()>>>,
}

impl WhereUi {
    pub fn new(
        texts: Rc<Texts>,
        client: Arc<Client>,
        tx: mpsc::Sender<Msg>,
        stack: &gtk4::Stack,
        setup_pw: Rc<RefCell<Option<Zeroizing<String>>>>,
    ) -> Rc<Self> {
        let t = &texts;
        let list = gtk4::ListBox::builder()
            .selection_mode(gtk4::SelectionMode::None)
            .css_classes(["boxed-list"])
            .visible(false)
            .build();
        let looking = style::Note::new("", &t.t("where.looking"));
        let more = style::Note::new("", &t.t("where.plug.more"));
        let plain_note = style::Note::new("warn", &t.t("where.plain.note"));
        let confirm = style::Note::new("", "");
        let note = style::Note::new("bad", "");
        let create = style::button(
            "object-select-symbolic",
            &t.t("where.create"),
            &["suggested-action", "pill"],
        );
        create.set_sensitive(false);
        let pool_btn = style::button("drive-multidisk-symbolic", &t.t("where.pool"), &["pill"]);
        let pool_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(8)
            .visible(false)
            .build();
        // The button and a "?" (owner 2026-12-12): what erasing a whole
        // disk means; encryption is a separate choice.
        let pool_row = gtk4::Box::builder()
            .spacing(style::px(8))
            .halign(gtk4::Align::Start)
            .build();
        let pool_help = t.t("where.pool.help");
        pool_row.append(&pool_btn);
        pool_row.append(&style::Help::new(&pool_help, &pool_help).button);
        pool_box.append(&pool_row);
        // No system password: the whole disk (always encrypted, ADR 0029)
        // is greyed with the reason (owner 2026-12-05).
        let pool_reason = style::Note::new(
            "",
            &crate::setup::text(
                t,
                "where.pool.needs_pw",
                "Using the whole disk always encrypts it, and encryption needs an Archive Lock Password (your ALP-OS Password). Go back to set one, or keep your photos in a folder.",
            ),
        );
        pool_reason.root.set_visible(false);
        pool_box.append(&pool_reason.root);
        // The list is read again every few seconds; Refresh does it now
        // (owner, 0.2.87).
        let refresh = style::button(
            "view-refresh-symbolic",
            &crate::setup::text(t, "install.refresh", "Refresh"),
            &["pill"],
        );
        refresh.set_halign(gtk4::Align::Start);
        let later = gtk4::Button::builder()
            .label(t.t("common.later"))
            .css_classes(["flat", "pill"])
            .build();
        let back = gtk4::Button::builder()
            .label(t.t("common.back"))
            .css_classes(["flat", "pill"])
            .visible(false)
            .build();
        let later_note = style::Note::new("", &t.t("where.later.note"));
        // Plain boxes: Back and Later on the left, the main button on the
        // right (the shared setup layout's footer).
        let buttons = gtk4::Box::builder()
            .spacing(12)
            .css_classes(["pin"])
            .build();
        buttons.append(&back);
        buttons.append(&later);
        buttons.append(&gtk4::Box::builder().hexpand(true).build());
        buttons.append(&create);
        stack.add_named(
            &crate::setup::page_at(
                t,
                STEP,
                ("drive-harddisk-symbolic", Tone::Teal),
                &crate::setup::text(
                    t,
                    "install.photos.title",
                    "Where should your photos be kept?",
                ),
                &t.t("where.sub"),
                &[
                    looking.root.upcast_ref(),
                    list.upcast_ref(),
                    more.root.upcast_ref(),
                    refresh.upcast_ref(),
                    plain_note.root.upcast_ref(),
                    confirm.root.upcast_ref(),
                    note.root.upcast_ref(),
                    buttons.upcast_ref(),
                    later_note.root.upcast_ref(),
                    pool_box.upcast_ref(),
                ],
                crate::style::SETUP_W,
            ),
            Some(PAGE),
        );
        let ui = Rc::new(WhereUi {
            texts: texts.clone(),
            client,
            tx,
            stack: stack.clone(),
            list,
            picks: RefCell::new(Vec::new()),
            places: RefCell::new(Vec::new()),
            sig: RefCell::new(None),
            looking,
            plain_note,
            confirm,
            note,
            create: create.clone(),
            pool_box,
            pool_btn: pool_btn.clone(),
            pool_reason,
            later: later.clone(),
            back: back.clone(),
            standalone: Cell::new(false),
            busy: Cell::new(false),
            locked: Cell::new(false),
            on_stick: Cell::new(false),
            skipped: RefCell::new(Vec::new()),
            setup_pw,
            open_pool: RefCell::new(None),
            pre: Cell::new(false),
            on_pick: RefCell::new(None),
            applying: Cell::new(false),
            on_applied: RefCell::new(None),
            on_done: RefCell::new(None),
        });
        {
            let u = ui.clone();
            create.connect_clicked(move |_| u.make());
            let u = ui.clone();
            pool_btn.connect_clicked(move |_| {
                if u.pre.get() {
                    u.picked_pre(Some(Pick::Pool));
                    return;
                }
                if let Some(f) = u.open_pool.borrow().as_ref() {
                    f(u.standalone.get());
                }
            });
            let u = ui.clone();
            later.connect_clicked(move |b| {
                if u.pre.get() {
                    u.picked_pre(Some(Pick::Later));
                    return;
                }
                if u.standalone.get() {
                    u.leave();
                    return;
                }
                b.set_sensitive(false);
                let skipped = place::skip_where(&u.skipped.borrow());
                u.call(move |c| {
                    WhereMsg::Skipped(c.post("live/setup/progress", &json!({"skipped": skipped})))
                });
            });
            let u = ui.clone();
            back.connect_clicked(move |_| {
                if u.pre.get() {
                    u.picked_pre(None);
                } else {
                    u.leave();
                }
            });
            let u = ui.clone();
            refresh.connect_clicked(move |_| {
                if !u.busy.get() {
                    // Drawn again even when nothing changed, so a press
                    // always shows the latest answer.
                    u.sig.borrow_mut().take();
                    u.scan();
                }
            });
        }
        // Ask for the list again while the page shows.
        let weak = Rc::downgrade(&ui);
        glib::timeout_add_local(SCAN, move || {
            let Some(u) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if u.showing() && !u.busy.get() {
                u.scan();
            }
            glib::ControlFlow::Continue
        });
        ui
    }

    fn call(&self, f: impl FnOnce(&Client) -> WhereMsg + Send + 'static) {
        let (c, tx) = (self.client.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Where(f(&c)));
        });
    }

    fn showing(&self) -> bool {
        self.stack.visible_child_name().as_deref() == Some(PAGE)
    }

    fn scan(&self) {
        self.call(|c| WhereMsg::Places(c.get("live/archive/candidates")));
    }

    /// The first setup's step (alpd's state): show the page, unless the
    /// install pages opened from it (the pool) are in use.
    pub fn show_step(&self, locked: bool, failed: Option<&str>, skipped: &[String]) {
        self.standalone.set(false);
        self.set_pre(false);
        *self.skipped.borrow_mut() = skipped.to_vec();
        self.set_locked(locked);
        let visible = self.stack.visible_child_name();
        if visible
            .as_deref()
            .is_some_and(|v| v == "install" || v.starts_with("install-"))
        {
            return;
        }
        if let Some(why) = failed
            && !self.busy.get()
        {
            self.note.say("bad", why);
            self.create.set_sensitive(!self.picks.borrow().is_empty());
        }
        if visible.as_deref() != Some(PAGE) {
            self.enter();
        }
    }

    /// Settings > Disk "Set up" while running from the stick without an
    /// archive.
    pub fn open_standalone(&self) {
        self.standalone.set(true);
        self.set_pre(false);
        self.note.set("");
        self.enter();
    }

    /// The first setup, password typed but not sent yet (setup.rs): the
    /// page asks where the photos go; nothing is made or erased here.
    pub fn show_pre(&self, no_password: bool) {
        self.standalone.set(false);
        let ok = alp_screen::model::setup::whole_disk_allowed(if no_password {
            alp_screen::model::setup::PwChoice::NoPassword
        } else {
            alp_screen::model::setup::PwChoice::Set
        });
        // The password is required in setup (0.2.89), and the whole disk no
        // longer forces encryption (owner 2026-12-12): always offered.
        let _ = ok;
        self.pool_btn.set_sensitive(true);
        self.pool_reason.root.set_visible(false);
        self.set_pre(true);
        self.later.set_sensitive(true);
        if self.stack.visible_child_name().as_deref() != Some(PAGE) {
            self.note.set("");
            self.enter();
        }
    }

    /// After the password was sent: makes the folder picked before it.
    /// With encryption chosen (the password kept for it) the folder is
    /// encrypted; the state read before the password does not say so yet.
    pub fn create_picked(&self, partuuid: &str) {
        self.set_pre(false);
        if self.setup_pw.borrow().is_some() {
            self.set_locked(true);
        }
        self.applying.set(true);
        self.make_on(partuuid.to_string());
    }

    /// After the password was sent: "Later" picked before it.
    pub fn skip_picked(&self) {
        self.set_pre(false);
        self.applying.set(true);
        self.later.set_sensitive(false);
        let skipped = place::skip_where(&self.skipped.borrow());
        self.call(move |c| {
            WhereMsg::Skipped(c.post("live/setup/progress", &json!({"skipped": skipped})))
        });
    }

    fn set_pre(&self, on: bool) {
        self.pre.set(on);
        if !on {
            self.pool_btn.set_sensitive(true);
            self.pool_reason.root.set_visible(false);
        }
        style::set_button_text(
            &self.create,
            &if on {
                self.texts.t("common.continue")
            } else {
                self.texts.t("where.create")
            },
        );
        self.back.set_visible(on || self.standalone.get());
        self.later.set_visible(!self.standalone.get());
        self.show_locked();
    }

    fn picked_pre(&self, p: Option<Pick>) {
        if let Some(f) = self.on_pick.borrow().as_ref() {
            f(p);
        }
    }

    /// Back from the pool's disk list: this page again, as it was opened.
    pub fn back_here(&self) {
        self.enter();
    }

    /// Facts from every state read: encryption chosen, and running from
    /// the stick.
    pub fn note_state(&self, w: &Value) {
        self.set_locked(alp_screen::model::setup::locked_files(w));
        self.on_stick
            .set(w["hardware"]["on_stick"].as_bool() == Some(true));
    }

    pub fn on_stick(&self) -> bool {
        self.on_stick.get()
    }

    fn enter(&self) {
        self.later.set_visible(!self.standalone.get());
        self.later.set_sensitive(true);
        self.back
            .set_visible(self.standalone.get() || self.pre.get());
        self.sig.borrow_mut().take();
        self.stack.set_visible_child_name(PAGE);
        self.scan();
    }

    fn set_locked(&self, locked: bool) {
        self.locked.set(locked);
        self.show_locked();
    }

    /// Before the encrypt question (`pre`) both ways are offered and the
    /// folder's note waits for that answer.
    fn show_locked(&self) {
        let (locked, pre) = (self.locked.get(), self.pre.get());
        self.plain_note.root.set_visible(!locked && !pre);
        self.pool_box.set_visible(locked || pre);
    }

    fn leave(&self) {
        self.standalone.set(false);
        if let Some(f) = self.on_done.borrow().as_ref() {
            f();
        }
    }

    fn picked(&self) -> Option<Place> {
        let picks = self.picks.borrow();
        let id = picks.iter().find(|(_, c)| c.is_active())?.0.clone();
        self.places
            .borrow()
            .iter()
            .find(|p| p.partuuid == id)
            .cloned()
    }

    fn make(&self) {
        let Some(p) = self.picked() else { return };
        if self.pre.get() {
            let label = if p.line.is_empty() {
                p.title.clone()
            } else {
                format!("{} · {}", p.title, p.line)
            };
            self.picked_pre(Some(Pick::Folder(p.partuuid, label)));
            return;
        }
        self.make_on(p.partuuid);
    }

    fn make_on(&self, partuuid: String) {
        self.busy.set(true);
        self.create.set_sensitive(false);
        self.note.say("", &self.texts.t("progress.step.preparing"));
        let mut body = json!({"partuuid": partuuid});
        let pw = if self.locked.get() {
            // Cloned, not taken: the recovery step uses it too, so it
            // does not ask again (setup.rs drops it when setup moves on).
            self.setup_pw.borrow().clone()
        } else {
            None
        };
        self.call(move |c| {
            if let Some(pw) = &pw {
                body["alp_password"] = json!(pw.as_str());
            }
            let r = c.post_slow("live/archive/create", &body);
            if let Some(Value::String(s)) = body.get_mut("alp_password") {
                zeroize::Zeroize::zeroize(s);
            }
            WhereMsg::Created(r)
        });
    }

    /// What is said about the chosen place before it is made.
    fn explain(&self) {
        let t = &self.texts;
        match self.picked() {
            Some(p) => {
                let mut s = t.fill(
                    "where.grow",
                    &[
                        ("free", &size(p.free_bytes)),
                        ("photos", &room_photos(p.room_bytes)),
                    ],
                );
                s.push(' ');
                s += &t.fill("where.confirm", &[("name", &p.title)]);
                s.push(' ');
                s += &t.t("where.check.note");
                self.confirm.say("", &s);
                self.create.set_sensitive(!self.busy.get());
            }
            None => {
                self.confirm.set("");
                self.create.set_sensitive(false);
            }
        }
    }

    fn show_places(self: &Rc<Self>, places: Vec<Place>) {
        let sig = place::signature(&places);
        if self.sig.borrow().as_deref() == Some(sig.as_str()) {
            return;
        }
        *self.sig.borrow_mut() = Some(sig);
        let was = self.picked().map(|p| p.partuuid);
        while let Some(r) = self.list.first_child() {
            self.list.remove(&r);
        }
        self.picks.borrow_mut().clear();
        let t = &self.texts;
        let mut group: Option<gtk4::CheckButton> = None;
        for p in &places {
            let mut sub = p.line.clone();
            if p.usable {
                sub += &format!(
                    " · {} · {}",
                    t.fill("where.free", &[("free", &size(p.free_bytes))]),
                    t.fill("where.room", &[("photos", &room_photos(p.room_bytes))])
                );
                if p.small() {
                    sub += "\n";
                    sub += &t.t("install.small");
                }
                if let Some(n) = &p.note {
                    sub += "\n";
                    sub += n;
                }
            } else {
                sub += "\n";
                sub += p.reason.as_deref().unwrap_or(&t.t("where.blocked"));
                if let Some(c) = &p.code {
                    sub += " ";
                    sub += &t.fill("where.code", &[("code", c)]);
                }
            }
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&p.title).as_str())
                .subtitle(glib::markup_escape_text(&sub).as_str())
                .subtitle_lines(0)
                .build();
            let icon = if p.small() && p.usable {
                style::chip("dialog-warning-symbolic", Tone::Warn, 20)
            } else {
                style::chip("drive-harddisk-symbolic", Tone::Teal, 20)
            };
            row.add_prefix(&icon);
            if p.usable {
                let c = gtk4::CheckButton::new();
                if let Some(g) = &group {
                    c.set_group(Some(g));
                }
                group.get_or_insert(c.clone());
                row.add_prefix(&c);
                row.set_activatable_widget(Some(&c));
                if p.recommended {
                    let tag = gtk4::Label::builder()
                        .label(t.t("where.recommended"))
                        .css_classes(["kind-badge"])
                        .valign(gtk4::Align::Center)
                        .build();
                    row.add_suffix(&tag);
                }
                let u = self.clone();
                c.connect_toggled(move |c| {
                    if c.is_active() {
                        u.explain();
                    }
                });
                self.picks.borrow_mut().push((p.partuuid.clone(), c));
            } else {
                row.set_sensitive(false);
            }
            self.list.append(&row);
        }
        *self.places.borrow_mut() = places;
        // Keep the place picked before; else the recommended one.
        let picks = self.picks.borrow();
        let keep = was.and_then(|id| picks.iter().find(|(p, _)| *p == id));
        if let Some((_, c)) = keep.or_else(|| picks.first()) {
            c.set_active(true);
        }
        let none = self.places.borrow().is_empty();
        self.list.set_visible(!none);
        if none {
            self.looking.say(
                "",
                &format!("{} {}", t.t("where.nodisk"), t.t("where.plug")),
            );
        } else if picks.is_empty() {
            self.looking.say("warn", &t.t("where.none.usable"));
        } else {
            self.looking.set("");
        }
        drop(picks);
        self.explain();
    }

    /// Tells setup.rs how the answer picked before the password went.
    fn applied(&self, ok: bool) {
        if self.applying.replace(false)
            && let Some(f) = self.on_applied.borrow().as_ref()
        {
            f(ok);
        }
    }

    pub fn handle(self: &Rc<Self>, m: WhereMsg) {
        let err = |e: &ApiError| {
            if e.message.is_empty() {
                self.texts.t(&e.key)
            } else {
                e.message.clone()
            }
        };
        match m {
            WhereMsg::Places(Ok(v)) => self.show_places(place::list(&v)),
            WhereMsg::Places(Err(e)) => {
                // archive.busy: it is being made; the state shows it.
                if e.key != "archive.busy" && self.sig.borrow().is_none() {
                    self.looking.say("bad", &err(&e));
                }
            }
            WhereMsg::Created(r) => {
                self.busy.set(false);
                match r {
                    // The job runs: setup shows its progress; from Settings
                    // the disk row says it is being made.
                    Ok(_) => {
                        self.note.set("");
                        self.applied(true);
                        if self.standalone.get() {
                            self.leave();
                        }
                    }
                    Err(e) => {
                        self.note.say("bad", &err(&e));
                        self.explain();
                        self.applied(false);
                    }
                }
            }
            WhereMsg::Skipped(r) => {
                self.later.set_sensitive(true);
                self.applied(r.is_ok());
                if let Err(e) = r {
                    self.note.say("bad", &err(&e));
                }
                let _ = self.tx.send(Msg::Refresh);
            }
        }
    }
}
