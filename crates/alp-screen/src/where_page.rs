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
//! - In the first setup this is the ONE disk choice (owner, 0.2.92 test):
//!   the list holds every disk that can keep the archive (USB and internal
//!   disks without another system, never the stick), a folder where the disk
//!   has a usable place, the whole disk (erased) where it has none. Which
//!   disk is asked once; whether it must be erased follows the encrypt
//!   answer, and the last page explains and confirms it (setup.rs).
//! - Under that list, "Keep a second copy on another disk" (owner, 0.2.93;
//!   off by default, first setup only): a second disk from the same list
//!   (never the first, only disks that can be erased), both erased and made
//!   a mirror by alpd (`install/plan` with two data disks). Greyed with a
//!   one-line reason when fewer than two disks can be erased, or when the
//!   disk picked first can only keep a folder ([`place::copy_offer`]).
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
use alp_screen::model::install::{self, Disk};
use alp_screen::model::place::{self, CopyOffer, Erasable, Place, Row, RowKind, SecondCopy};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::Msg;
use crate::style::{self, Tone};

/// The stack page's name.
pub const PAGE: &str = alp_screen::bootpage::WHERE;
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
    /// With the words the "Ready to set up" page shows for it, and the
    /// same disk as a whole disk when it can be erased instead (encryption
    /// needs that: [`Pick::effective`]).
    Folder(String, String, Option<Erasable>),
    /// Whole disks, erased and prepared (a disk without a usable place,
    /// or a folder disk when encryption is chosen; two disks with the
    /// second copy on, the one picked in the list first). With the words
    /// the "Ready to set up" page shows for them. Erased only after that
    /// page's confirmation, with a fresh plan (install.rs `erase_picked`).
    Erase(Vec<Erasable>, String),
    /// "Later": no backup disk yet.
    Later,
    /// Installed system, first start (ADR 0032): the photos disks picked
    /// and confirmed on the install pages; prepared right after the
    /// password is sent.
    Disks(crate::install::DisksPick),
    /// The stick's setup (0.3): a disk card of ALP-OS Live Archive, "Keep
    /// ALP-Archive inside this computer" or Restore, picked on the install
    /// pages (any delete confirmed there in the wizard); erased and
    /// prepared, or opened again, right after the password is sent.
    Card(alp_screen::disk_cards::StickPick),
}

/// What the page says to setup.rs in its first-start, before-password
/// form: a pick, or `None` for Back (to the password page).
pub type PickHook = Box<dyn Fn(Option<Pick>)>;

/// Told whether the answer picked before the password was applied.
pub type AppliedHook = Box<dyn Fn(bool)>;

impl Pick {
    /// What is made when `encrypt` is the answer: encryption needs a
    /// disk that is erased and prepared, so a folder on a disk that can
    /// be erased becomes that disk; the rest stays as picked.
    pub fn effective(&self, encrypt: bool) -> Pick {
        match self {
            Pick::Folder(_, label, Some(e)) if encrypt => {
                Pick::Erase(vec![e.clone()], label.clone())
            }
            other => other.clone(),
        }
    }
}

pub enum WhereMsg {
    /// With the number of the look they belong to.
    Places(u64, Result<Value, ApiError>),
    /// `install/disks`: the whole disks, for the single list.
    Disks(u64, Result<Value, ApiError>),
    Created(Result<Value, ApiError>),
    Skipped(Result<Value, ApiError>),
}

pub struct WhereUi {
    texts: Rc<Texts>,
    client: Arc<Client>,
    tx: mpsc::Sender<Msg>,
    stack: gtk4::Stack,
    list: gtk4::ListBox,
    /// Usable rows and their radio buttons, by index into `rows`.
    picks: RefCell<Vec<(usize, gtk4::CheckButton)>>,
    /// The rows drawn.
    rows: RefCell<Vec<Row>>,
    /// The last answers: alpd's places, and (first setup only) its whole
    /// disks; the list is drawn when both are in.
    places: RefCell<Option<Vec<Place>>>,
    disks: RefCell<Option<Vec<Disk>>>,
    /// The look that is under way, how many of its answers are missing, and
    /// whether another one was asked for meanwhile.
    look: Cell<u64>,
    waits: Cell<u32>,
    again: Cell<bool>,
    /// Why there is no Back (the password is saved already).
    noback: style::Note,
    /// The first setup's "Keep a second copy on another disk" (off by
    /// default): the switch, why it cannot be used, the second disk's list.
    copy: RefCell<SecondCopy>,
    copy_box: gtk4::Box,
    copy_switch: adw::SwitchRow,
    copy_reason: style::Note,
    copy_head: gtk4::Label,
    copy_list: gtk4::ListBox,
    /// The second list's radio buttons, by disk name.
    copy_picks: RefCell<Vec<(String, gtk4::CheckButton)>>,
    /// The second list last drawn.
    copy_sig: RefCell<Option<String>>,
    /// The page itself sets the switch or a radio button (no answer).
    syncing: Cell<bool>,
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
    /// ALP-OS Live Portable was chosen (folders only, never an erase).
    portable: Cell<bool>,
    /// Gets the answer in that form (wired in main.rs).
    pub on_pick: RefCell<Option<PickHook>>,
    /// The answer picked before the password is being applied
    /// ([`Self::create_picked`], [`Self::skip_picked`]).
    applying: Cell<bool>,
    /// The place that was picked went (its disk was unplugged): nothing is
    /// picked until the person does it, or opens the page anew.
    went: Cell<bool>,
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
            .css_classes(["flat", "pill", "way-back"])
            .visible(false)
            .build();
        let later_note = style::Note::new("", &t.t("where.later.note"));
        // About the Later button: there only with it.
        later
            .bind_property("visible", &later_note.root, "visible")
            .sync_create()
            .build();
        // Where Back is not possible (the password is saved already), the
        // reason in plain words instead of a missing button.
        let noback = style::Note::new("", &t.t("setup.noback.where"));
        noback.root.set_visible(false);
        // Under the list (owner, 0.2.93): a second copy on another disk,
        // off by default; only in the first setup.
        let copy_switch = adw::SwitchRow::builder()
            .title(t.t("where.copy.title"))
            .subtitle(t.t("where.copy.sub"))
            .subtitle_lines(0)
            .active(false)
            .build();
        let copy_row = gtk4::ListBox::builder()
            .selection_mode(gtk4::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        copy_row.append(&copy_switch);
        let copy_reason = style::Note::new("", "");
        copy_reason.root.set_visible(false);
        let copy_head = gtk4::Label::builder()
            .label(t.t("where.copy.second"))
            .halign(gtk4::Align::Start)
            .wrap(true)
            .visible(false)
            .build();
        let copy_list = gtk4::ListBox::builder()
            .selection_mode(gtk4::SelectionMode::None)
            .css_classes(["boxed-list"])
            .visible(false)
            .build();
        let copy_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(8)
            .visible(false)
            .build();
        copy_box.append(&copy_row);
        copy_box.append(&copy_reason.root);
        copy_box.append(&copy_head);
        copy_box.append(&copy_list);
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
                    copy_box.upcast_ref(),
                    more.root.upcast_ref(),
                    refresh.upcast_ref(),
                    plain_note.root.upcast_ref(),
                    confirm.root.upcast_ref(),
                    note.root.upcast_ref(),
                    buttons.upcast_ref(),
                    noback.root.upcast_ref(),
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
            rows: RefCell::new(Vec::new()),
            places: RefCell::new(None),
            disks: RefCell::new(None),
            look: Cell::new(0),
            waits: Cell::new(0),
            again: Cell::new(false),
            noback,
            copy: RefCell::new(SecondCopy::default()),
            copy_box,
            copy_switch: copy_switch.clone(),
            copy_reason,
            copy_head,
            copy_list,
            copy_picks: RefCell::new(Vec::new()),
            copy_sig: RefCell::new(None),
            syncing: Cell::new(false),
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
            portable: Cell::new(false),
            on_pick: RefCell::new(None),
            applying: Cell::new(false),
            went: Cell::new(false),
            on_applied: RefCell::new(None),
            on_done: RefCell::new(None),
        });
        {
            let u = ui.clone();
            create.connect_clicked(move |_| u.make());
            let u = ui.clone();
            pool_btn.connect_clicked(move |_| {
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
                if u.busy.replace(true) {
                    return;
                }
                b.set_sensitive(false);
                u.create.set_sensitive(false);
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
            copy_switch.connect_active_notify(move |s| {
                if u.syncing.get() {
                    return;
                }
                let now = u.copy.borrow().clone();
                let next = if s.is_active() {
                    now.switched_on(&u.rows.borrow(), u.picked_index())
                } else {
                    SecondCopy { on: false, ..now }
                };
                *u.copy.borrow_mut() = next;
                u.explain();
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
        if self.waits.get() > 0 {
            // One look at a time: once more after this one.
            self.again.set(true);
            return;
        }
        let n = self.look.get().wrapping_add(1);
        self.look.set(n);
        self.waits.set(1 + u32::from(self.pre.get()));
        self.call(move |c| WhereMsg::Places(n, c.get("live/archive/candidates")));
        // The first setup's single list also knows the whole disks.
        if self.pre.get() {
            self.call(move |c| WhereMsg::Disks(n, c.get("live/install/disks")));
        }
    }

    /// An answer of look `n` came: whether it is of the look now, and
    /// whether that one is over.
    fn answered(&self, n: u64) -> (bool, bool) {
        if n != self.look.get() || self.waits.get() == 0 {
            return (false, false);
        }
        self.waits.set(self.waits.get() - 1);
        let over = self.waits.get() == 0;
        if over && self.again.replace(false) && self.showing() {
            self.scan();
        }
        (true, over)
    }

    /// The look that is under way.
    #[cfg(test)]
    pub fn look_now(&self) -> u64 {
        self.look.get()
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
            self.create.set_sensitive(self.picked().is_some());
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
        self.later.set_sensitive(!self.busy.get());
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
        self.busy.set(true);
        self.create.set_sensitive(false);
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
        self.noback.root.set_visible(!on && !self.standalone.get());
        self.later.set_visible(!self.standalone.get());
        // The second copy is only a first-setup answer (Settings keeps
        // its own way to a mirror).
        self.copy_box.set_visible(on);
        self.show_locked();
    }

    fn picked_pre(&self, p: Option<Pick>) {
        if let Some(f) = self.on_pick.borrow().as_ref() {
            f(p);
        }
    }

    /// The disk picked could not be made ready after the password was sent
    /// (setup.rs `pick_applied`): this page again, with the reason.
    pub fn show_failure(&self, why: &str) {
        self.standalone.set(false);
        self.set_pre(false);
        self.note.say("bad", why);
        self.enter();
    }

    /// Back from the pool's disk list: this page again. Reached from the
    /// first setup only after the password was sent (the confirmed erase
    /// handed to the install pages, install.rs), so never in the
    /// before-password form: Continue then makes a folder at once and Back
    /// is replaced by the note, as after a failed erase.
    pub fn back_here(&self) {
        if self.pre.get() {
            self.set_pre(false);
        }
        self.enter();
    }

    /// The setup's answers are forgotten (setup.rs `forget_answers`): the
    /// second copy is off again.
    pub fn reset_copy(&self) {
        *self.copy.borrow_mut() = SecondCopy::default();
        self.syncing.set(true);
        self.copy_switch.set_active(false);
        self.syncing.set(false);
        self.copy_head.set_visible(false);
        self.copy_list.set_visible(false);
    }

    /// Facts from every state read: encryption chosen, and running from
    /// the stick.
    pub fn note_state(&self, w: &Value) {
        self.set_locked(alp_screen::model::setup::locked_files(w));
        self.on_stick
            .set(w["hardware"]["on_stick"].as_bool() == Some(true));
    }

    /// The way chosen on the first install page: Portable lists folders
    /// only.
    pub fn set_portable(&self, on: bool) {
        if self.portable.replace(on) != on {
            *self.sig.borrow_mut() = None;
        }
    }

    pub fn on_stick(&self) -> bool {
        self.on_stick.get()
    }

    /// Opened from Settings (not a setup step): setup's end leaves it be.
    pub fn opened_from_settings(&self) -> bool {
        self.standalone.get()
    }

    fn enter(&self) {
        self.later.set_visible(!self.standalone.get());
        self.later.set_sensitive(!self.busy.get());
        // Nothing of the last visit can be chosen: its disks may be gone.
        self.went.set(false);
        self.rows.borrow_mut().clear();
        self.create.set_sensitive(false);
        self.confirm.set("");
        self.back
            .set_visible(self.standalone.get() || self.pre.get());
        self.noback
            .root
            .set_visible(!self.standalone.get() && !self.pre.get());
        self.sig.borrow_mut().take();
        // Both answers are asked again on every visit.
        self.places.borrow_mut().take();
        self.disks.borrow_mut().take();
        // Answers of the visit before do not count.
        self.look.set(self.look.get().wrapping_add(1));
        self.waits.set(0);
        self.again.set(false);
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
        // The first setup has one list (the whole disk is a row in it); the
        // separate "erase a disk" way is only for Settings.
        self.pool_box.set_visible(locked && !pre);
    }

    fn leave(&self) {
        self.standalone.set(false);
        if let Some(f) = self.on_done.borrow().as_ref() {
            f();
        }
    }

    /// The row picked.
    fn picked(&self) -> Option<Row> {
        let i = self.picked_index()?;
        self.rows.borrow().get(i).cloned()
    }

    /// Its index in the rows drawn.
    fn picked_index(&self) -> Option<usize> {
        let picks = self.picks.borrow();
        Some(picks.iter().find(|(_, c)| c.is_active())?.0)
    }

    /// The whole disk a row is on, in words ("Model · 500 GB"): what is
    /// erased, not the folder place.
    fn disk_label(r: &Row) -> String {
        match &r.info {
            Some(d) if d.model.is_empty() => format!("{} · {}", d.name, d.size),
            Some(d) => format!("{} · {}", d.model, d.size),
            None => Self::label_of(r),
        }
    }

    /// What is on a disk now, in plain words.
    fn disk_words(&self, d: &Disk) -> String {
        let t = &self.texts;
        let (kind, label) = install::plain_contents(&d.contents);
        let w = match kind {
            "empty" => t.t("disk.has.empty"),
            "windows" => t.t("disk.has.windows"),
            "bitlocker" => t.t("disk.has.bitlocker"),
            "linux" => t.t("disk.has.linux"),
            "mac" => t.t("disk.has.mac"),
            "alp_install" => t.t("disk.has.alp_install"),
            _ => t.t("disk.has.files"),
        };
        match label {
            Some(l) => format!("{w} (\u{201c}{l}\u{201d})"),
            None => w,
        }
    }

    /// "USB disk" or "inside this computer": the two kinds the list mixes.
    fn disk_where(&self, d: &Disk) -> String {
        self.texts.t(if d.usb {
            "where.kind.usb"
        } else {
            "where.kind.internal"
        })
    }

    /// The second copy made to fit the list and the disk picked in it:
    /// the switch (greyed with a one-line reason when it cannot be used)
    /// and the second disk's list (every other disk that can be erased,
    /// never the one picked first).
    fn sync_copy(self: &Rc<Self>) {
        if !self.pre.get() {
            self.copy_box.set_visible(false);
            return;
        }
        self.copy_box.set_visible(true);
        let t = &self.texts;
        let rows = self.rows.borrow().clone();
        let first = self.picked_index();
        let offer = place::copy_offer(&rows, first);
        let fit = self.copy.borrow().fit(&rows, first);
        *self.copy.borrow_mut() = fit.clone();
        self.syncing.set(true);
        self.copy_switch.set_active(fit.on);
        self.copy_switch
            .set_sensitive(matches!(offer, CopyOffer::Ready(_)));
        self.syncing.set(false);
        match &offer {
            CopyOffer::Ready(_) => self.copy_reason.root.set_visible(false),
            CopyOffer::TooFew => self.copy_reason.say("", &t.t("where.copy.too_few")),
            CopyOffer::FirstCannot => self.copy_reason.say("", &t.t("where.copy.first")),
        }
        let others = match offer {
            CopyOffer::Ready(o) => o,
            _ => Vec::new(),
        };
        let shown = fit.on && !others.is_empty();
        self.copy_head.set_visible(shown);
        self.copy_list.set_visible(shown);
        let mine: Vec<Row> = others.iter().map(|&i| rows[i].clone()).collect();
        let sig = place::rows_signature(&mine);
        if self.copy_sig.borrow().as_deref() != Some(sig.as_str()) {
            *self.copy_sig.borrow_mut() = Some(sig);
            self.draw_copy_list(&mine);
        }
        self.syncing.set(true);
        for (d, c) in self.copy_picks.borrow().iter() {
            if fit.disk.as_deref() == Some(d.as_str()) && !c.is_active() {
                c.set_active(true);
            }
        }
        self.syncing.set(false);
    }

    /// The second disk's list: the same words and warnings as the first
    /// list's whole-disk rows (everything on it is deleted).
    fn draw_copy_list(self: &Rc<Self>, rows: &[Row]) {
        let t = &self.texts;
        while let Some(r) = self.copy_list.first_child() {
            self.copy_list.remove(&r);
        }
        self.copy_picks.borrow_mut().clear();
        let mut group: Option<gtk4::CheckButton> = None;
        for r in rows {
            let (title, mut sub, small) = match &r.info {
                Some(d) => (
                    if d.model.is_empty() {
                        d.name.clone()
                    } else {
                        d.model.clone()
                    },
                    format!(
                        "{} · {} · {}",
                        d.size,
                        self.disk_where(d),
                        self.disk_words(d)
                    ),
                    d.small,
                ),
                None => (Self::label_of(r), String::new(), false),
            };
            sub += "\n";
            sub += &t.t("where.copy.row");
            if small {
                sub += "\n";
                sub += &t.t("install.small");
            }
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&title).as_str())
                .subtitle(glib::markup_escape_text(&sub).as_str())
                .subtitle_lines(0)
                .build();
            row.add_prefix(&if small {
                style::chip("dialog-warning-symbolic", Tone::Warn, 20)
            } else {
                style::chip("drive-harddisk-symbolic", Tone::Teal, 20)
            });
            let c = gtk4::CheckButton::new();
            if let Some(g) = &group {
                c.set_group(Some(g));
            }
            group.get_or_insert(c.clone());
            row.add_prefix(&c);
            row.set_activatable_widget(Some(&c));
            let (u, disk) = (self.clone(), r.disk.clone());
            c.connect_toggled(move |c| {
                if u.syncing.get() || !c.is_active() {
                    return;
                }
                u.copy.borrow_mut().disk = Some(disk.clone());
                u.explain();
            });
            self.copy_picks.borrow_mut().push((r.disk.clone(), c));
            self.copy_list.append(&row);
        }
    }

    /// With the second copy on: both disks to erase, or `None` while the
    /// second disk is not picked.
    fn mirror_pair(&self) -> Option<(Erasable, Erasable)> {
        if !self.pre.get() {
            return None;
        }
        place::mirror_pair(
            &self.rows.borrow(),
            self.picked_index(),
            &self.copy.borrow(),
        )
    }

    fn copy_on(&self) -> bool {
        self.pre.get() && self.copy.borrow().on
    }

    fn label_of(r: &Row) -> String {
        match (&r.place, &r.info) {
            (Some(p), _) if p.line.is_empty() => p.title.clone(),
            (Some(p), _) => format!("{} · {}", p.title, p.line),
            (None, Some(d)) if d.model.is_empty() => format!("{} · {}", d.name, d.size),
            (None, Some(d)) => format!("{} · {}", d.model, d.size),
            (None, None) => r.disk.clone(),
        }
    }

    fn make(&self) {
        let Some(r) = self.picked() else { return };
        let label = Self::label_of(&r);
        if self.copy_on() {
            // Both disks erased; nothing else is made here (the last page
            // explains and confirms it).
            let Some((a, b)) = self.mirror_pair() else {
                return;
            };
            let second = self
                .rows
                .borrow()
                .iter()
                .find(|x| x.disk == b.disk && x.kind != RowKind::Blocked)
                .map(Self::disk_label)
                .unwrap_or_else(|| b.disk.clone());
            let label = self.texts.fill(
                "where.copy.label",
                &[("a", &Self::disk_label(&r)), ("b", &second)],
            );
            self.picked_pre(Some(Pick::Erase(vec![a, b], label)));
            return;
        }
        if self.pre.get() {
            let pick = match (r.kind, r.place, r.erasable) {
                (RowKind::Folder, Some(p), e) => Pick::Folder(p.partuuid, label, e),
                (RowKind::Erase, _, Some(e)) => Pick::Erase(vec![e], label),
                _ => return,
            };
            self.picked_pre(Some(pick));
            return;
        }
        if let Some(p) = r.place {
            self.make_on(p.partuuid);
        }
    }

    fn make_on(&self, partuuid: String) {
        // One answer at a time: this, or "Later" (K089-01).
        if self.busy.replace(true) {
            return;
        }
        self.create.set_sensitive(false);
        self.later.set_sensitive(false);
        self.note.wait(&self.texts.t("progress.step.preparing"));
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
    fn explain(self: &Rc<Self>) {
        let t = &self.texts;
        self.sync_copy();
        if self.copy_on() {
            // Two disks erased: said here, explained and confirmed on the
            // last page.
            let ready = self.mirror_pair().is_some();
            self.confirm.say(
                "",
                &t.t(if ready {
                    "where.copy.note"
                } else {
                    "where.copy.pick"
                }),
            );
            self.create.set_sensitive(ready && !self.busy.get());
            return;
        }
        match self.picked() {
            Some(r) if r.kind == RowKind::Erase => {
                // Nothing is erased here: the last page explains it and asks
                // (after the encrypt question).
                self.confirm.say("", &t.t("where.erase.note"));
                self.create.set_sensitive(!self.busy.get());
            }
            Some(Row { place: Some(p), .. }) => {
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
            _ => {
                self.confirm.set("");
                self.create.set_sensitive(false);
            }
        }
    }

    /// Draws the list when the answers are in (the first setup waits for
    /// both lists; the other forms need only the places).
    fn redraw(self: &Rc<Self>) {
        let places = self.places.borrow().clone();
        let disks = self.disks.borrow().clone();
        let (Some(places), disks) = (places, disks) else {
            return;
        };
        let disks = if self.pre.get() {
            let Some(d) = disks else { return };
            d
        } else {
            Vec::new()
        };
        let rows = place::rows(&places, &disks);
        let rows = if self.portable.get() {
            place::portable_only(rows)
        } else {
            rows
        };
        let sig = place::rows_signature(&rows);
        if self.sig.borrow().as_deref() == Some(sig.as_str()) {
            return;
        }
        *self.sig.borrow_mut() = Some(sig);
        let was = self.picked().map(|r| (r.disk, r.place.map(|p| p.partuuid)));
        while let Some(r) = self.list.first_child() {
            self.list.remove(&r);
        }
        self.picks.borrow_mut().clear();
        let t = &self.texts;
        let mut group: Option<gtk4::CheckButton> = None;
        let words = |d: &Disk| self.disk_words(d);
        let where_is = |d: &Disk| self.disk_where(d);
        for (i, r) in rows.iter().enumerate() {
            let usable = r.kind != RowKind::Blocked;
            let (title, mut sub) = match (&r.place, &r.info) {
                (Some(p), info) => {
                    let mut line = p.line.clone();
                    if let Some(d) = info {
                        line += &format!(" · {}", where_is(d));
                    }
                    (p.title.clone(), line)
                }
                (None, Some(d)) => (
                    if d.model.is_empty() {
                        d.name.clone()
                    } else {
                        d.model.clone()
                    },
                    format!("{} · {}", d.size, where_is(d)),
                ),
                (None, None) => (r.disk.clone(), String::new()),
            };
            let small = match (&r.place, &r.info) {
                (Some(p), _) => p.small(),
                (None, Some(d)) => d.small,
                _ => false,
            };
            match r.kind {
                RowKind::Folder => {
                    if let Some(p) = &r.place {
                        sub += &format!(
                            " · {} · {}",
                            t.fill("where.free", &[("free", &size(p.free_bytes))]),
                            t.fill("where.room", &[("photos", &room_photos(p.room_bytes))])
                        );
                        if let Some(n) = &p.note {
                            sub += "\n";
                            sub += n;
                        }
                    }
                    if small {
                        sub += "\n";
                        sub += &t.t("install.small");
                    }
                }
                RowKind::Erase => {
                    if let Some(d) = &r.info {
                        sub += &format!(" · {}", words(d));
                    }
                    sub += "\n";
                    sub += &t.t("where.erase.row");
                    if small {
                        sub += "\n";
                        sub += &t.t("install.small");
                    }
                }
                RowKind::Blocked => {
                    sub += "\n";
                    let why = match &r.reason {
                        Some((key, en)) if !key.is_empty() => {
                            let k = format!("install.reason.{key}");
                            // One short line, like the install pages' greyed rows.
                            t.get(&k).unwrap_or_else(|| en.clone())
                        }
                        Some((_, text)) => text.clone(),
                        None => t.t("where.blocked"),
                    };
                    sub += &why;
                    if let Some(c) = &r.code {
                        sub += " ";
                        sub += &t.fill("where.code", &[("code", c)]);
                    }
                }
            }
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&title).as_str())
                .subtitle(glib::markup_escape_text(&sub).as_str())
                .subtitle_lines(0)
                .build();
            let icon = if small && usable {
                style::chip("dialog-warning-symbolic", Tone::Warn, 20)
            } else {
                style::chip("drive-harddisk-symbolic", Tone::Teal, 20)
            };
            row.add_prefix(&icon);
            if usable {
                let c = gtk4::CheckButton::new();
                if let Some(g) = &group {
                    c.set_group(Some(g));
                }
                group.get_or_insert(c.clone());
                row.add_prefix(&c);
                row.set_activatable_widget(Some(&c));
                if r.recommended {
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
                        u.went.set(false);
                        u.explain();
                    }
                });
                self.picks.borrow_mut().push((i, c));
            } else {
                row.set_sensitive(false);
            }
            self.list.append(&row);
        }
        let none = rows.is_empty();
        *self.rows.borrow_mut() = rows;
        // Keep the place picked before; else the recommended one.
        let picks = self.picks.borrow();
        let had = was.is_some();
        let keep = was.and_then(|(disk, part)| {
            let rs = self.rows.borrow();
            picks
                .iter()
                .find(|(i, _)| {
                    rs.get(*i).is_some_and(|r| {
                        r.disk == disk && r.place.as_ref().map(|p| &p.partuuid) == part.as_ref()
                    })
                })
                .cloned()
        });
        let first = || {
            let rs = self.rows.borrow();
            let said = |(i, _): &&(usize, gtk4::CheckButton)| rs[*i].recommended;
            picks.iter().find(said).or(picks.first()).cloned()
        };
        // The disk that was picked is gone: another one is the person's to
        // pick, never by itself under a button that goes on.
        if had && keep.is_none() {
            self.went.set(true);
        }
        let pick = if had || self.went.get() {
            keep
        } else {
            first()
        };
        if let Some((_, c)) = pick {
            c.set_active(true);
        }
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
            WhereMsg::Places(n, _) | WhereMsg::Disks(n, _) if !self.answered(n).0 => {}
            WhereMsg::Places(_, Ok(v)) => {
                *self.places.borrow_mut() = Some(place::list(&v));
                self.redraw();
            }
            // Without the disk list the places stand alone: setup never
            // waits on it. What was read before stays.
            WhereMsg::Disks(_, r) => {
                let mut disks = self.disks.borrow_mut();
                match r {
                    Ok(v) => *disks = Some(install::disks(&v)),
                    Err(_) => {
                        disks.get_or_insert_default();
                    }
                }
                drop(disks);
                self.redraw();
            }
            WhereMsg::Places(_, Err(e)) => {
                // archive.busy: it is being made; the state shows it.
                if e.key != "archive.busy" && self.sig.borrow().is_none() {
                    self.looking.say("bad", &err(&e));
                }
            }
            WhereMsg::Created(r) => {
                self.busy.set(false);
                self.later.set_sensitive(true);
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
                self.busy.set(false);
                self.later.set_sensitive(true);
                self.explain();
                self.applied(r.is_ok());
                if let Err(e) = r {
                    self.note.say("bad", &err(&e));
                }
                let _ = self.tx.send(Msg::Refresh);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One disk choice; the encrypt answer decides whether it is erased
    /// (owner, 0.2.92 test).
    #[test]
    fn encryption_turns_a_folder_on_an_erasable_disk_into_the_whole_disk() {
        let e = Erasable {
            disk: "sdb".into(),
            contents: vec!["exfat \"Photos\" (500 GB)".into()],
            ..Erasable::default()
        };
        let folder = Pick::Folder("p1".into(), "Photos".into(), Some(e.clone()));
        // Not encrypted: the folder, nothing erased.
        assert_eq!(folder.effective(false), folder);
        // Encrypted: the same disk, erased (explained and confirmed on the
        // last page).
        assert_eq!(
            folder.effective(true),
            Pick::Erase(vec![e.clone()], "Photos".into())
        );
        // A folder on a disk that cannot be erased stays a folder.
        let stuck = Pick::Folder("p2".into(), "Stick".into(), None);
        assert_eq!(stuck.effective(true), stuck);
        // A disk that is erased anyway stays so either way; Later too.
        let erase = Pick::Erase(vec![e.clone()], "Disk".into());
        assert_eq!(erase.effective(false), erase);
        assert_eq!(Pick::Later.effective(true), Pick::Later);
        // Two disks (the second copy): both erased, either answer.
        let b = Erasable {
            disk: "nvme1n1".into(),
            ..Erasable::default()
        };
        let mirror = Pick::Erase(vec![e, b], "Both".into());
        assert_eq!(mirror.effective(false), mirror);
        assert_eq!(mirror.effective(true), mirror);
    }
}
