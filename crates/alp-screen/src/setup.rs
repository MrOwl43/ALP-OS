// SPDX-License-Identifier: AGPL-3.0-or-later
//! First-start pages of the installed system (plan `0.2.8-first-start.md`,
//! step 4): choose the password, watch the archive being made on the disks
//! chosen in the installer, make the recovery code (shown once, three
//! words typed back), connect a phone, finish. When the installer kept an
//! old archive (plan `0.2.8-reopen-archive.md`), the archive step asks for
//! its recovery words instead and no new code is made. Every step is an alpd call;
//! which page shows comes from alpd's state ([`model::setup::step`]), so a
//! restart continues where setup stopped.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc;

use alp_screen::api::{ApiError, Client};
use alp_screen::i18n::Texts;
use alp_screen::model::setup::{self, LockView, Prep, PwAnswers, PwPage, Step};
use gtk4::prelude::*;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::Msg;
use crate::style::{self, Tone};
use crate::where_page::Pick;

mod lock_page;
pub(crate) mod milestones;
pub(crate) mod summary;

use summary::{Change, Line};

/// The number of first-start steps shown ("Step 5 of 9"): welcome,
/// network, time zone (its own page, setup v3), place (install or keep the
/// stick), password, photos' place, encrypt or not, recovery code, phone
/// (ADR 0034). Without encryption there is no recovery code, see
/// [`steps_total`].
const STEPS: usize = 9;
/// The summary is wide: one line per answer, as in the demo.
const SUMMARY_W: i32 = 1060;
/// The steps before this module's pages (welcome.rs and the install page).
const BEFORE: usize = 4;
/// The time zone's step (welcome.rs), right after Network.
pub(crate) const ZONE_STEP: usize = 3;
/// The place step (install, or keep the stick) is only shown when running
/// from the stick; an installed system goes on without it, and the count
/// must not jump from step 2 to step 4 (UX review 2026-11-29).
pub(crate) fn place_shown(w: &Value) -> bool {
    w["hardware"]["on_stick"].as_bool() == Some(true)
        || w["setup"]["place"].as_str() == Some("choose")
}

/// "Step 4 of 7 · Password" (UX review 0.2.86, P1 setup 1): the step's
/// name after the count, like the 0.2.7 step bar. `name` is a text key.
pub(crate) fn step_words(t: &Texts, n: usize, of: usize, name: &str) -> String {
    text(t, "setup.step.named", "Step {n} of {of} · {name}")
        .replace("{n}", &n.to_string())
        .replace("{of}", &of.to_string())
        .replace("{name}", &t.t(name))
}

/// The name of a setup page's step (a text key), see [`step_words`].
pub(crate) fn step_name(page: &str) -> &'static str {
    match page {
        p if p == PAGES[7] => "setup.name.protect",
        p if p == PAGES[8] => "setup.name.ready",
        p if p == PAGES[0] => "step.3",
        p if p == PAGES[13] => "setup.name.name",
        p if p == PAGES[1] || p == crate::where_page::PAGE => "step.4",
        p if p == PAGES[6]
            || p == PAGES[9]
            || p == PAGES[10]
            || p == PAGES[11]
            || p == PAGES[2]
            || p == PAGES[3] =>
        {
            "step.5"
        }
        _ => "step.6",
    }
}

/// The number of steps this person sees: no place step on an installed
/// system, no recovery code without encryption.
pub(crate) fn steps_total(place: bool, open: bool) -> usize {
    STEPS - usize::from(!place) - usize::from(open)
}

/// The step number of a setup page (demo 0.28 order): the archive's place
/// (the Where page on the stick, the install pages on an installed
/// system), encrypt or not, the password (the summary, the archive being
/// made and the old archive's words count with it), recovery, phone last.
/// The stick has the place step before all of them.
pub(crate) fn page_step(page: &str, place: bool, of: usize) -> usize {
    let stick = usize::from(place);
    match page {
        p if p == crate::where_page::PAGE || p == "install" => 4 + stick,
        p if p == PAGES[7] => 5 + stick,
        // The archive's name and the password are one step.
        p if p == PAGES[0]
            || p == PAGES[13]
            || p == PAGES[8]
            || p == PAGES[1]
            || p == PAGES[6]
            || p == PAGES[9]
            || p == PAGES[10]
            || p == PAGES[11] =>
        {
            6 + stick
        }
        p if p == PAGES[2] || p == PAGES[3] => 7 + stick,
        _ => of,
    }
}

/// The `password/setup` body: encrypted (no `protection`), open files
/// with a password (`console`), or open files without one (`none`, never
/// with encryption: no ALPArchive password and no maintenance login).
pub(crate) fn setup_body(pw: &str, encrypt: Option<bool>, no_pw: bool) -> Value {
    match (encrypt, no_pw) {
        (Some(false), true) => json!({"password": "", "protection": "none"}),
        (Some(false), false) => json!({"password": pw, "protection": "console"}),
        _ => json!({"password": pw}),
    }
}

/// The words of a new recovery code (ADR 0013; 12 from 0.3, owner
/// decision 2026-12-21).
const WORDS: usize = 12;
/// The longest name alpd keeps for an archive.
pub(crate) const NAME_MAX: i32 = 40;
/// Words on a recovery paper made before 0.3; still typed to reopen.
const LEGACY_WORDS: usize = 15;

/// Place `cells` (one per word) in two columns read downwards, as in the
/// demo: 12 words in columns of six, 15 in columns of eight. Cells past
/// `n` are hidden, with their entries.
fn lay_out_words(grid: &gtk4::Grid, cells: &[gtk4::Box], n: usize) {
    let rows = n.div_ceil(2).max(1);
    for (i, cell) in cells.iter().enumerate() {
        if cell.parent().is_some() {
            grid.remove(cell);
        }
        let shown = i < n;
        cell.set_visible(shown);
        if let Some(e) = cell.last_child() {
            e.set_visible(shown);
        }
        if shown {
            grid.attach(cell, (i / rows) as i32, (i % rows) as i32, 1, 1);
        }
    }
}

pub enum SetupMsg {
    Password(Result<Value, ApiError>),
    PoolStarted(Result<Value, ApiError>),
    /// `archive/reopen-pool` answered (the job then shows in the state).
    Reopen(Result<Value, ApiError>),
    /// `archive/test-old` answered for the restore page's secret (a typed
    /// password comes back, to set this computer up with it).
    TestOld(
        Result<Value, ApiError>,
        alp_screen::restore_view::Tab,
        Zeroizing<String>,
    ),
    /// `archive/test-old` answered for the rpw page's old password.
    RpwOld(Result<Value, ApiError>, Zeroizing<String>),
    RecoveryMade(Result<Value, ApiError>),
    Committed(Result<Value, ApiError>),
    /// Skip (recovery) or finish: the answer only matters when it failed.
    Saved(Result<Value, ApiError>),
    /// `install/finish` answered: a failure is shown on the loading page,
    /// where the person waits (audit K083-01).
    InstallFinished(Result<Value, ApiError>),
    /// Setup v3: `install/start` answered (the job then shows in the state).
    InstallStarted(Result<Value, ApiError>),
    /// Setup v3: `install/prepare` answered.
    Prepared(Result<Value, ApiError>),
    /// `archive/cancel` answered (the state then shows the stop).
    Cancelled(Result<Value, ApiError>),
}

/// Where a click on a done step leads when it is not one of this module's
/// pages ([`SetupUi::jump`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Jump {
    Welcome,
    Network,
    Zone,
    Place,
}

/// The page of a done step's dot before the password.
pub(crate) fn early_jump(n: usize) -> Jump {
    match n {
        1 => Jump::Welcome,
        2 => Jump::Network,
        ZONE_STEP => Jump::Zone,
        _ => Jump::Place,
    }
}

/// Opens a question of the summary again.
type ChangeHook = Rc<dyn Fn(Change)>;

/// Opens a page before this module's (wired in main.rs).
pub type JumpHook = Rc<dyn Fn(Jump)>;

/// Shows a page for a setup step (the Where page, wired in main.rs).
pub type StepHook = Box<dyn Fn(&Step)>;

/// Back from the protect step: `true` when the place step is part of this
/// setup (wired in main.rs).
pub type BackHook = Rc<dyn Fn(bool)>;

/// Opens the install pages for the first start's photos disks: `true`
/// before the password is sent (wired in main.rs).
pub type DisksHook = Rc<dyn Fn(bool)>;

/// A hook taken out of its cell before the call (no borrow held while it
/// runs): a disk's name.
pub type NameHook = Rc<dyn Fn(String)>;

/// A hook taken out of its cell before the call: a yes or no.
pub type FlagHook = Rc<dyn Fn(bool)>;

/// The pages this module adds to the stack.
const PAGES: [&str; 14] = [
    "setup-password",
    "setup-pool",
    "setup-recovery",
    "setup-confirm",
    "setup-phone",
    "setup-installed",
    "setup-words",
    "setup-protect",
    "setup-summary",
    // ADR 0041 (demo 0.28 `restored`, `restorefail`).
    "setup-restored",
    "setup-restorefail",
    // Demo 0.28 `rpw`: "Do you remember your ALP-OS Password?".
    "setup-rpw",
    // Demo 0.28 `done`: WELCOME HOME!, before Home opens.
    "setup-home",
    // Demo 0.28 `name`: "Name your ALP-Archive".
    "setup-name",
];

pub struct SetupUi {
    texts: Rc<Texts>,
    client: Arc<Client>,
    tx: mpsc::Sender<Msg>,
    stack: gtk4::Stack,
    /// What the new archive is called (demo 0.28 `name`), and whether that
    /// page was answered.
    name: gtk4::Entry,
    named: Cell<bool>,
    /// Signed in (`Ctx::open`): new recovery words are shown only then.
    open: Rc<Cell<bool>>,
    // Password.
    pw1: gtk4::PasswordEntry,
    pw2: gtk4::PasswordEntry,
    pw_go: gtk4::Button,
    /// What the password still needs, beside Continue.
    pw_why: gtk4::Label,
    pw_note: style::Note,
    /// Encrypt the archive (0.2.7 "protect" step, owner 2026-11-26):
    /// `None` until chosen this start; `Some(false)`: files stay open and
    /// the password only guards this screen ("console", ADR 0016).
    encrypt: Cell<Option<bool>>,
    /// The place step is shown in this setup ([`place_shown`]).
    place: Cell<bool>,
    /// The password typed and checked on the password page, not sent yet
    /// (owner's 0.2.87 order: password, photos disk, then encrypt or
    /// keep open; `password/setup` fixes the protection, so it is sent
    /// only after that answer). Memory only, wiped when sent or left.
    held: RefCell<Option<Zeroizing<String>>>,
    /// The photos' place picked on the Where page before the password is
    /// sent (running from the stick).
    chosen: RefCell<Option<Pick>>,
    /// `password/setup` is out, or it was accepted and "Later" on the
    /// disk step is still being sent ([`PwAnswers::saving`]).
    sending: Cell<bool>,
    /// `password/setup` is out (no answer yet), and when it was accepted:
    /// signed-out state reads in between are the save's own wait
    /// ([`setup::holds_signed_out`], laptop report 0.2.93).
    /// When the `password/setup` request went out (None: not out).
    pw_out: Cell<Option<std::time::Instant>>,
    pw_answered: Cell<Option<std::time::Instant>>,
    /// "No password" on the keep-open confirm (both paths, owner
    /// 2026-12-01): protection `none`, nothing typed is sent.
    no_pw: Cell<bool>,
    /// Setup v3 (ADR 0034): the disk ALPArchive is installed on, picked
    /// in the place step on this screen (nothing erased yet).
    system: RefCell<Option<String>>,
    /// Setup v3: `install/start` was sent from the loading page.
    installing: Cell<bool>,
    /// Setup v3: `install/prepare` was sent.
    prep_sent: Cell<bool>,
    /// alpd refused it; the page says why until the person goes back.
    prep_refused: Cell<bool>,
    /// Setup v3: `install/finish` was sent.
    finish_sent: Cell<bool>,
    /// It failed, and the page says so with "Try again".
    finish_failed: Cell<bool>,
    /// Setup v3: the words page shows the installed archive's words
    /// (`install/words`), not a code made with `recovery/create`.
    install_words: Cell<bool>,
    /// Setup v3: the install stopped or preparing failed; the loading
    /// page's button goes back instead of retrying the pool.
    install_back: Cell<bool>,
    /// Setup v3: the install pages' photos question for the picked disk.
    pub show_install_photos: RefCell<Option<NameHook>>,
    /// Setup v3: back to "Which disk?" (keeping it), from the password page.
    pub back_to_system: RefCell<Option<Rc<dyn Fn()>>>,
    /// 0.3 stick cards: back to the way's disk cards, from the password
    /// page (main.rs).
    pub back_to_cards: RefCell<Option<Rc<dyn Fn()>>>,
    /// Opens the ways page after a restart with the password saved
    /// (`true`: the saved setup is encrypted).
    pub open_ways: RefCell<Option<FlagHook>>,
    /// Shows the Where page in its before-password form (main.rs).
    pub show_where_pre: RefCell<Option<FlagHook>>,
    /// Installed system whose seed leaves the photos disks to be chosen
    /// (`pool` `choose`, ADR 0032).
    choose: Cell<bool>,
    /// The install pages in their first-start form: `true` before the
    /// password is sent (main.rs).
    pub show_disks: RefCell<Option<DisksHook>>,
    /// After the password is set: makes the picked place (main.rs).
    pub after_password: RefCell<Option<crate::where_page::PickHook>>,
    /// Every answer is forgotten: the Where page's own answers too (the
    /// second copy off again; main.rs).
    pub on_forget: RefCell<Option<Box<dyn Fn()>>>,
    /// The lock page: its two cards and "Pay Attention!".
    lock: Rc<lock_page::LockPage>,
    lock_view: Cell<LockView>,
    /// The password fields (hidden while "already set" shows).
    pw_form: gtk4::Box,
    /// "System password already set" (or none chosen) and Change.
    pw_set_box: gtk4::Box,
    pw_set_label: style::Note,
    /// "Continue without a password?" with its slide.
    pw_none_box: gtk4::Box,
    pw_none_slide: gtk4::Scale,
    protect_go: gtk4::Button,
    /// Back and Continue under the protect choice.
    protect_nav: gtk4::Box,
    /// "Ready to set up": the answers in words, and the one button that
    /// sends them (UX strategy 0.2.89).
    summary_rows: gtk4::Box,
    /// Opens one of its questions again.
    summary_change: RefCell<Option<ChangeHook>>,
    /// Opens Network or the time zone again from the summary (main.rs);
    /// without it those lines have no Change.
    pub open_early: RefCell<Option<JumpHook>>,
    /// The network in words, from the last state read (empty: none yet).
    net_words: RefCell<String>,
    summary_why: gtk4::Label,
    summary_go: gtk4::Button,
    summary_back: gtk4::Button,
    /// Disks that hold files are erased: the slide to the end (the only
    /// confirm), then the button.
    summary_warn: style::Note,
    summary_slide: gtk4::Scale,
    summary_slide_hint: gtk4::Label,
    /// "Saving your password…" on the protect page ([`PwPage::Saving`]).
    protect_wait: gtk4::Box,
    protect_spin: gtk4::Spinner,
    /// Back from the protect step (main.rs): the place step when it is
    /// part of this setup (`true`), else Network.
    pub back: std::cell::RefCell<Option<BackHook>>,
    // Archive being made.
    /// The steps of "Setting up ALP-OS.".
    ms: milestones::Milestones,
    pool_line: style::Note,
    pool_retry: gtk4::Button,
    /// Stops a plain folder being made (`archive/cancel`), the only work
    /// alpd can still stop after "Set up ALP-OS" ([`setup::leave_after`]).
    pool_cancel: gtk4::Button,
    /// What Cancel does, or why going back is not possible here.
    pool_why: gtk4::Label,
    pool_asked: Cell<bool>,
    // Old archive opened again with its recovery words.
    words: Vec<gtk4::Entry>,
    words_form: gtk4::Box,
    pp_on: gtk4::CheckButton,
    pp: gtk4::PasswordEntry,
    words_go: gtk4::Button,
    /// The restored page's "Where ALP-OS runs now", on the stick only.
    restored_where: gtk4::Box,
    restored_phones: gtk4::Box,
    home_more: gtk4::Label,
    words_note: style::Note,
    /// An `archive/reopen-pool` call is out.
    words_busy: Cell<bool>,
    /// The note shows the answer to the last call (newer than the job).
    words_answered: Cell<bool>,
    // Recovery code.
    rec_pw: gtk4::PasswordEntry,
    /// "Set up later" under the words: only from Settings, never in first
    /// setup (only those who encrypt get the words, and they must keep
    /// them; UX gate pass 1).
    rec_later_box: gtk4::Box,
    rec_ask: gtk4::Box,
    rec_make: gtk4::Button,
    rec_what: style::Note,
    /// The sheet with the recovery words, and its word labels (shown once).
    rec_paper: gtk4::Box,
    rec_words: Vec<gtk4::Label>,
    rec_keep: style::Pill,
    rec_saved: gtk4::Button,
    rec_note: style::Note,
    /// Why there is no Back from the words (first setup only).
    rec_why: gtk4::Label,
    asked: Cell<[usize; 3]>,
    confirm_labels: [gtk4::Label; 3],
    confirm_entries: [gtk4::Entry; 3],
    confirm_go: gtk4::Button,
    confirm_note: style::Note,
    // Phone.
    /// Opens the pairing pages (wired in main.rs).
    pub phone_connect: gtk4::Button,
    /// Opens the install pages (wired in main.rs): the place step.
    pub open_install: std::cell::RefCell<Option<Rc<dyn Fn()>>>,
    /// Shows the Where page for its step (wired in main.rs, `where_page`).
    pub show_where: std::cell::RefCell<Option<StepHook>>,
    /// "Keep running from this USB stick" was picked in the place step on
    /// this screen (owner 2026-11-29: no disk is chosen there; alpd says
    /// the place is settled once the password is set).
    kept_stick: Cell<bool>,
    /// The archive's disk is picked on the 0.3 stick cards (Live Archive,
    /// inside this computer, Restore), not on the Where page.
    stick_cards: Cell<bool>,
    /// The ALP password just set with encryption, for the Where page's
    /// new archive (shared with it); forgotten when setup moves on.
    pub setup_pw: Rc<std::cell::RefCell<Option<Zeroizing<String>>>>,
    phone_note: style::Note,
    /// Why no phone can be paired yet (the gallery is starting).
    phone_wait: style::Note,
    /// "Your phone is connected" (a paired or backing-up phone): then
    /// Finish replaces "Connect" and "Skip".
    phone_ok: style::Note,
    phone_done: gtk4::Button,
    phone_later: gtk4::Button,
    /// WELCOME HOME!: "Open Home" ends the setup.
    home_go: gtk4::Button,
    home_enc: style::LockPill,
    home_gallery: gtk4::Label,
    home_note: style::Note,
    /// "Advanced" on the phone step: remote access, so phones paired now
    /// can already use it (ADR 0033; the block is placed by main.rs).
    pub phone_advanced: gtk4::Box,
    /// The recovery pages were opened from Settings (a code made or
    /// replaced later), not by first-start setup.
    standalone: Cell<bool>,
    /// Where Settings goes after such a code is saved or left.
    pub on_standalone_done: std::cell::RefCell<Option<Box<dyn Fn()>>>,
    /// The restore pages' parts (ADR 0041, `restore_page.rs`).
    restore: crate::restore_page::RestoreUi,
}

pub(crate) fn text(t: &Texts, key: &str, fallback: &str) -> String {
    let s = t.t(key);
    if s == key { fallback.to_string() } else { s }
}

/// One first-start page: the step, a big icon, the title and the lead
/// line centred; the rest left-aligned for easy reading, in a card.
fn page(
    t: &Texts,
    step: usize,
    head: (&str, Tone),
    title: &str,
    lead: &str,
    rest: &[&gtk4::Widget],
    width: i32,
) -> gtk4::Widget {
    page_at(t, step + BEFORE, head, title, lead, rest, width)
}

/// [`page`] with the step number as shown (1 to [`STEPS`]).
pub(crate) fn page_at(
    t: &Texts,
    step: usize,
    (icon, tone): (&str, Tone),
    title: &str,
    lead: &str,
    rest: &[&gtk4::Widget],
    width: i32,
) -> gtk4::Widget {
    let steps = style::steps(
        step,
        STEPS,
        &text(t, "setup.step", "Step {n} of {of}")
            .replace("{n}", &step.to_string())
            .replace("{of}", &STEPS.to_string()),
    );
    let head = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(10))
        .build();
    // No icon (page one, which must fit 1366 x 768): no hero tile.
    if !icon.is_empty() {
        head.append(&match icon {
            "alp:lockO" | "alp:lockC" => style::hero_large(icon, tone),
            _ => style::hero(icon, tone),
        });
    }
    head.append(&style::text(title, &["title-1"], true));
    if !lead.is_empty() {
        head.append(&style::text(lead, &["lead"], true));
    }
    // The main buttons (marked `pin`, or a blue button directly on the
    // page) stay in view under the scrolling page, so a small screen or
    // large text never hides "Continue".
    let is_pin = |w: &&gtk4::Widget| {
        w.has_css_class("pin") || (w.is::<gtk4::Button>() && w.has_css_class("suggested-action"))
    };
    let pins: Vec<&gtk4::Widget> = rest.iter().copied().filter(is_pin).collect();
    let mut all: Vec<&gtk4::Widget> = vec![steps.upcast_ref(), head.upcast_ref()];
    all.extend(rest.iter().copied().filter(|w| !pins.contains(w)));
    let page: gtk4::Widget = match pins.as_slice() {
        [] => style::scroll(&style::panel(&all, width)).upcast(),
        [one] => style::panel_pinned(&all, one, width).upcast(),
        many => style::panel_pinned(&all, style::foot_row(many).upcast_ref(), width).upcast(),
    };
    style::motion::comes_in(&page);
    page
}

/// One line of facts: an icon tile, a title and a sentence.
pub(crate) fn answer_row(icon: &str, tone: Tone, title: &str, line: &str) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .spacing(style::px(14))
        .css_classes(["fact-row"])
        .build();
    b.append(&style::chip(icon, tone, 22));
    let words = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(2))
        .valign(gtk4::Align::Center)
        .hexpand(true)
        .build();
    if !title.is_empty() {
        words.append(&style::text(title, &["heading"], false));
    }
    words.append(&style::text(line, &["row-line"], false));
    b.append(&words);
    b
}

/// Rows close together in a column narrower than the page, as the demo's
/// lists are.
fn narrow(rows: &[&gtk4::Box], width: i32) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(8))
        .margin_start(style::px((style::SETUP_W - width) / 2))
        .margin_end(style::px((style::SETUP_W - width) / 2))
        .build();
    for r in rows {
        b.append(*r);
    }
    b
}

/// The page's buttons at its foot: `left` (Back), then the others at the
/// right, the main one last.
fn foot(left: Option<&gtk4::Button>, right: &[&gtk4::Button]) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .spacing(style::px(12))
        .css_classes(["pin"])
        .build();
    if let Some(l) = left {
        b.append(l);
    }
    b.append(&gtk4::Box::builder().hexpand(true).build());
    for r in right {
        b.append(*r);
    }
    b
}

fn main_button(icon: &str, s: &str) -> gtk4::Button {
    style::button(icon, s, &["suggested-action", "pill"])
}

/// Why a page after the point of no return has no Back
/// ([`setup::Leave::Stay`]): a quiet line in the pinned footer.
fn why_line(t: &Texts, key: &str, fallback: &str) -> gtk4::Label {
    let l = style::text(
        &text(t, key, fallback),
        &["dim-label", "caption", "pin"],
        true,
    );
    l.set_justify(gtk4::Justification::Center);
    l
}

/// One line of a live tick list: a grey dot until the rule is met, then a
/// green tick.
#[derive(Clone)]
struct Tick {
    root: gtk4::Box,
    icon: gtk4::Image,
}

impl Tick {
    fn new(s: &str) -> Self {
        let root = gtk4::Box::builder()
            .spacing(style::px(8))
            .css_classes(["tick"])
            .build();
        let icon = style::icon("radio-symbolic", 13);
        icon.add_css_class("dim-label");
        root.append(&icon);
        root.append(&style::text(s, &["dim-label"], false));
        Tick { root, icon }
    }

    fn set(&self, met: bool) {
        self.icon.set_icon_name(Some(if met {
            "object-select-symbolic"
        } else {
            "radio-symbolic"
        }));
        if met {
            self.icon.remove_css_class("dim-label");
            self.icon.add_css_class("success");
        } else {
            self.icon.remove_css_class("success");
            self.icon.add_css_class("dim-label");
        }
    }
}

/// What the phone needs, in one line: the free photo app (named once,
/// here) and the same home network as this computer. Also in Settings >
/// Phones.
/// The phone step's line once a phone is connected: its name, then how
/// many photos are kept (or the reminder to turn on backup in the app).
pub(crate) fn phone_line(t: &Texts, name: &str, photos: u64) -> String {
    let first = if name.is_empty() {
        t.t("phone.connected")
    } else {
        t.fill("phone.connected.dev", &[("name", name)])
    };
    let then = if photos > 0 {
        t.fill(
            "phone.step.kept",
            &[("done", &alp_screen::model::home::number(photos))],
        )
    } else {
        t.t("phone.autobackup")
    };
    format!("{first} {then}")
}

pub(crate) fn app_note(t: &Texts) -> String {
    t.fill("phone.app.note", &[("app", &t.t("phone.app.name"))])
}

pub(crate) fn error_text(t: &Texts, e: &ApiError) -> String {
    t.err(&e.key, &e.message)
}

/// The recovery words on a white "sheet of paper": three columns of four,
/// read down each column (1-4, 5-8, 9-12), a large clear typeface,
/// each word with its number. Returns the sheet and the 12 word labels.
fn paper(t: &Texts) -> (gtk4::Box, Vec<gtk4::Label>) {
    let sheet = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(12))
        .css_classes(["paper"])
        .build();
    sheet.update_property(&[gtk4::accessible::Property::Label(&t.t("recovery.key"))]);
    let grid = gtk4::Grid::builder()
        .row_spacing(style::px(8))
        .column_spacing(style::px(18))
        .column_homogeneous(true)
        .halign(gtk4::Align::Center)
        .build();
    let mut words = Vec::with_capacity(WORDS);
    for i in 0..WORDS {
        let cell = word_cell(i);
        let w = gtk4::Label::builder()
            .css_classes(["word"])
            .xalign(0.0)
            .build();
        cell.append(&w);
        grid.attach(&cell, (i / 6) as i32, (i % 6) as i32, 1, 1);
        words.push(w);
    }
    sheet.append(&grid);
    (sheet, words)
}

/// One word's card with its number on a blue disc.
fn word_cell(i: usize) -> gtk4::Box {
    let cell = gtk4::Box::builder()
        .spacing(style::px(10))
        .width_request(style::px(280))
        .css_classes(["word-cell"])
        .build();
    cell.append(
        &gtk4::Label::builder()
            .label((i + 1).to_string())
            .css_classes(["word-n"])
            .valign(gtk4::Align::Center)
            .build(),
    );
    cell
}

/// The entries for typing a recovery code, laid out like the sheet it was
/// written on: three columns read down, numbered. 12 words by default; a
/// link switches to the recovery words of a paper made before 0.3. Hidden
/// entries are not visible (`Entry::is_visible`), so callers read only the
/// shown ones. Pasting or typing the whole code into one entry spreads it
/// out.
pub(crate) fn word_sheet(t: &Texts) -> (gtk4::Box, Vec<gtk4::Entry>) {
    let sheet = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .css_classes(["paper"])
        .build();
    sheet.update_property(&[gtk4::accessible::Property::Label(&t.t("recovery.key"))]);
    let grid = gtk4::Grid::builder()
        .row_spacing(style::px(10))
        .column_spacing(style::px(20))
        .column_homogeneous(true)
        .halign(gtk4::Align::Center)
        .build();
    let mut entries = Vec::with_capacity(LEGACY_WORDS);
    let mut cells = Vec::with_capacity(LEGACY_WORDS);
    for i in 0..LEGACY_WORDS {
        let cell = word_cell(i);
        let e = gtk4::Entry::builder()
            .width_chars(11)
            .css_classes(["word-entry"])
            .input_hints(gtk4::InputHints::NO_SPELLCHECK | gtk4::InputHints::LOWERCASE)
            .build();
        // Its name for screen readers (no tooltip over the typing).
        e.update_property(&[gtk4::accessible::Property::Label(
            &t.fill("recovery.confirm.n", &[("n", &(i + 1).to_string())]),
        )]);
        e.set_hexpand(true);
        cell.append(&e);
        cells.push(cell);
        entries.push(e);
    }
    lay_out_words(&grid, &cells, WORDS);
    // "My paper has 15 words" (made before 0.3) and back.
    let switch = gtk4::Button::builder()
        .label(t.t("recovery.legacy.15"))
        .css_classes(["flat", "link"])
        .halign(gtk4::Align::Center)
        .build();
    let to12 = Rc::new(t.t("recovery.legacy.12"));
    let to15 = Rc::new(t.t("recovery.legacy.15"));
    let cells = Rc::new(cells);
    // Show `n` entries and name the other layout on the link.
    let set_count = {
        let (grid, cells, switch) = (grid.clone(), cells.clone(), switch.clone());
        let (to12, to15) = (to12.clone(), to15.clone());
        Rc::new(move |n: usize| {
            lay_out_words(&grid, &cells, n);
            switch.set_label(if n == LEGACY_WORDS { &to12 } else { &to15 });
        })
    };
    let shown = |all: &[gtk4::Entry]| {
        all.iter()
            .filter(|e| WidgetExt::is_visible(*e))
            .count()
            .max(1)
    };
    // Several words in one entry (pasted, or typed with spaces): one per
    // entry from here on. More words than shown (a 15-word paper pasted
    // into the 12-word sheet) switch to the 15-word layout first, so no
    // word lands in a hidden entry.
    for (i, e) in entries.iter().enumerate() {
        let all = entries.clone();
        let set_count = set_count.clone();
        e.connect_changed(move |e| {
            let text = e.text();
            let parts: Vec<&str> = text.split_whitespace().collect();
            if parts.len() < 2 && !text.ends_with(' ') {
                return;
            }
            let parts: Vec<Zeroizing<String>> = parts
                .iter()
                .map(|p| Zeroizing::new(p.to_string()))
                .collect();
            if i + parts.len() > shown(&all) && i + parts.len() <= LEGACY_WORDS {
                set_count(LEGACY_WORDS);
            }
            let visible = shown(&all);
            // The keyboard moves on at once (the next key lands in the next
            // word); the texts are set after this change is done (GTK
            // refuses edits inside it).
            let next = (i + parts.len()).min(visible - 1);
            if let Some(n) = all.get(next) {
                n.grab_focus();
            }
            let (e, all) = (e.clone(), all.clone());
            gtk4::glib::idle_add_local_once(move || {
                if parts.is_empty() {
                    e.set_text("");
                }
                for (k, w) in parts.iter().enumerate().take(visible.saturating_sub(i)) {
                    if let Some(target) = all.get(i + k) {
                        target.set_text(w);
                    }
                }
                if let Some(n) = all.get(next) {
                    n.set_position(-1);
                }
            });
        });
        // Enter goes to the next shown word.
        if let Some(n) = entries.get(i + 1).cloned() {
            e.connect_activate(move |_| {
                if WidgetExt::is_visible(&n) {
                    n.grab_focus();
                }
            });
        }
    }
    sheet.append(&grid);
    {
        let cells = cells.clone();
        switch.connect_clicked(move |_| {
            let legacy = cells.last().is_some_and(|c| !c.is_visible());
            set_count(if legacy { LEGACY_WORDS } else { WORDS });
        });
    }
    sheet.append(&switch);
    (sheet, entries)
}

impl SetupUi {
    pub fn new(
        texts: Rc<Texts>,
        client: Arc<Client>,
        tx: mpsc::Sender<Msg>,
        stack: &gtk4::Stack,
        open: Rc<Cell<bool>>,
    ) -> Rc<Self> {
        let t = &texts;
        let restore = crate::restore_page::RestoreUi::new(t);
        // 1. Password.
        let pw1 = gtk4::PasswordEntry::builder().hexpand(true).build();
        let pw2 = gtk4::PasswordEntry::builder().hexpand(true).build();
        let pw_go = main_button("go-next-symbolic", &t.t("common.continue"));
        let pw_back = style::button("go-previous-symbolic", &t.t("common.back"), &["pill"]);
        let pw_nav = gtk4::Box::builder()
            .spacing(style::px(12))
            .css_classes(["pin"])
            .build();
        pw_nav.append(&pw_back);
        pw_nav.append(&gtk4::Box::builder().hexpand(true).build());
        let pw_why = style::text(&t.t("pw.why"), &["dim-label"], false);
        pw_why.set_valign(gtk4::Align::Center);
        pw_nav.append(&pw_why);
        pw_nav.append(&pw_go);
        // Errors and "working" only; the rules are the live ticks below.
        let pw_note = style::Note::new("", "");
        // The rules as a live tick list under the fields (UX review 0.2.86,
        // P1 setup 7): nothing is sent, only the two fields are compared.
        let pw_len = Tick::new(&text(t, "pw.tick.length", "At least 8 characters"));
        let pw_same = Tick::new(&text(t, "pw.tick.match", "Both match"));
        let ticks = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(2))
            .build();
        ticks.append(&pw_len.root);
        ticks.append(&pw_same.root);
        // Weak, fair or strong (demo 0.28, task L5): a hint only, the two
        // ticks decide; nothing is kept or sent.
        let pw_strength = style::text("", &["dim-label"], false);
        pw_strength.set_visible(false);
        ticks.append(&pw_strength);
        {
            let (a, b) = (pw1.clone(), pw2.clone());
            let (len, same, word) = (pw_len.clone(), pw_same.clone(), pw_strength.clone());
            let t2 = t.clone();
            let (go, why) = (pw_go.clone(), pw_why.clone());
            let check = Rc::new(move || {
                let (x, y) = (
                    Zeroizing::new(a.text().to_string()),
                    Zeroizing::new(b.text().to_string()),
                );
                let c = alp_screen::password_rules::check(&x, &y);
                len.set(c.long_enough);
                same.set(c.both_match);
                go.set_sensitive(c.ok());
                if let Some(k) = c.why_key() {
                    why.set_label(&t2.t(k));
                }
                why.set_visible(!c.ok());
                word.set_visible(c.strength.is_some());
                if let Some(st) = c.strength {
                    word.set_label(&t2.t(st.label_key()));
                }
            });
            let c = check.clone();
            pw1.connect_changed(move |_| c());
            pw2.connect_changed(move |_| check());
        }
        // Setup v3 (owner 2026-12-05): the fields in one box, so that
        // coming back shows "System password already set" instead, and
        // "Continue without a password" behind a confirm with a slide.
        let pw_form = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .build();
        pw_form.append(&style::field(&t.t("pw.label"), &pw1));
        pw_form.append(&style::field(&t.t("pw.again"), &pw2));
        // "Show" for both fields at once, and why we ask for care (?).
        let show = gtk4::CheckButton::with_label(&t.t("pw.show"));
        {
            let (a, b) = (pw1.clone(), pw2.clone());
            show.connect_toggled(move |c| {
                for e in [&a, &b] {
                    style::show_password(e, c.is_active());
                }
            });
            // Hidden again every time the page opens.
            let c = show.clone();
            pw_form.connect_unmap(move |_| c.set_active(false));
        }
        let show_row = gtk4::Box::builder().spacing(style::px(10)).build();
        show_row.append(&show);
        show_row.append(&style::Help::new(&t.t("pw.help"), &t.t("pw.help")).button);
        pw_form.append(&show_row);
        pw_form.append(&ticks);
        let pw_none_ask = gtk4::Button::builder()
            .label(text(t, "pw.none.ask", "Continue without a password"))
            .css_classes(["flat", "pill"])
            .halign(gtk4::Align::Start)
            .build();
        // The ALP-OS Password is required in setup (spec 0.2.89 R1, owner's
        // 0.2.88 feedback): the "without a password" path is not offered.
        pw_none_ask.set_visible(false);
        pw_form.append(&pw_none_ask);
        let pw_set_label = style::Note::new("ok", "");
        let pw_change = gtk4::Button::builder()
            .label(text(t, "pw.change", "Change"))
            .css_classes(["pill"])
            .halign(gtk4::Align::Start)
            .build();
        let pw_set_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(10))
            .visible(false)
            .build();
        pw_set_box.append(&pw_set_label.root);
        pw_set_box.append(&pw_change);
        let pw_none_slide = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, 0.0, 100.0, 1.0);
        style::hold_to_confirm(&pw_none_slide);
        pw_none_slide.set_draw_value(false);
        let pw_none_go = gtk4::Button::builder()
            .label(text(t, "pw.none.ask", "Continue without a password"))
            .css_classes(["pill", "destructive-action"])
            .sensitive(false)
            .build();
        let pw_none_back = style::button("go-previous-symbolic", &t.t("common.back"), &["pill"]);
        let pw_none_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(10))
            .visible(false)
            .build();
        for (k, fallback) in [
            (
                "pw.none.warn",
                "Without a password, anyone at this computer can change its settings. The maintenance login stays off until you set a password.",
            ),
            (
                "pw.none.no_encrypt",
                "Without a password your archive cannot be encrypted: your files stay plain and readable on another computer.",
            ),
        ] {
            pw_none_box.append(&style::Note::new("warn", &text(t, k, fallback)).root);
        }
        pw_none_box.append(&style::text(
            &text(t, "pw.none.slide", "Slide to the end to confirm."),
            &["dim-label"],
            false,
        ));
        pw_none_box.append(&pw_none_slide);
        let pw_none_nav = gtk4::Box::builder().spacing(style::px(12)).build();
        pw_none_nav.append(&pw_none_back);
        pw_none_nav.append(&gtk4::Box::builder().hexpand(true).build());
        pw_none_nav.append(&pw_none_go);
        pw_none_box.append(&pw_none_nav);
        stack.add_named(
            &page(
                t,
                1,
                ("alp:pwd", Tone::Blue),
                &t.t("pw.title"),
                &t.t("pw.lead"),
                &[
                    pw_form.upcast_ref(),
                    pw_set_box.upcast_ref(),
                    pw_none_box.upcast_ref(),
                    pw_note.root.upcast_ref(),
                    pw_nav.upcast_ref(),
                ],
                crate::style::SETUP_W,
            ),
            Some(PAGES[0]),
        );

        // 1b. What the new archive is called (demo 0.28 `name`).
        let name = gtk4::Entry::builder()
            .max_length(NAME_MAX)
            .hexpand(true)
            .placeholder_text(t.t("name3.hint"))
            .build();
        let name_go = main_button("go-next-symbolic", &t.t("common.continue"));
        name_go.set_sensitive(false);
        let name_back = style::button("go-previous-symbolic", &t.t("common.back"), &["pill"]);
        let name_why = style::text(&t.t("name3.why"), &["dim-label"], false);
        name_why.set_hexpand(true);
        name_why.set_xalign(1.0);
        let name_nav = gtk4::Box::builder()
            .spacing(style::px(12))
            .css_classes(["pin"])
            .build();
        name_nav.append(&name_back);
        name_nav.append(&name_why);
        name_nav.append(&name_go);
        {
            let (go, why, t2) = (name_go.clone(), name_why.clone(), t.clone());
            name.connect_changed(move |e| {
                let typed = !e.text().trim().is_empty();
                go.set_sensitive(typed);
                why.set_label(&t2.t(if typed { "name3.next" } else { "name3.why" }));
            });
        }
        let name_later = gtk4::Box::builder().spacing(style::px(8)).build();
        name_later.append(&style::text(&t.t("name3.later"), &[], false));
        name_later.append(&style::Help::new(&t.t("name3.help"), &t.t("name3.help")).button);
        stack.add_named(
            &page(
                t,
                1,
                ("alp:person", Tone::Violet),
                &t.t("name3.title"),
                &t.t("name3.sub"),
                &[
                    style::field(&t.t("name3.label"), &name).upcast_ref(),
                    name_later.upcast_ref(),
                    name_nav.upcast_ref(),
                ],
                crate::style::SETUP_W,
            ),
            Some(PAGES[13]),
        );

        // 1a. "Do you want to lock your ALP-Archive?" (demo 0.28: after the
        // disk, before the password).
        let lock = Rc::new(lock_page::LockPage::new(t));
        let protect_go = main_button("go-next-symbolic", &t.t("common.continue"));
        let protect_back = style::button("go-previous-symbolic", &t.t("common.back"), &["pill"]);
        let protect_nav = gtk4::Box::builder()
            .spacing(style::px(12))
            .css_classes(["pin"])
            .build();
        protect_nav.append(&protect_back);
        protect_nav.append(&gtk4::Box::builder().hexpand(true).build());
        protect_nav.append(&protect_go);
        // While the password is saved (it can take 30 seconds): a calm
        // wait on this page, not the empty password form again (laptop
        // report 0.2.88: it looked like the password was asked twice).
        let protect_spin = gtk4::Spinner::new();
        let protect_wait = gtk4::Box::builder()
            .spacing(style::px(12))
            .halign(gtk4::Align::Center)
            .visible(false)
            .build();
        protect_wait.append(&protect_spin);
        protect_wait.append(&style::text(
            &text(
                t,
                "setup.saving",
                "Saving your password and your choices. This can take up to 30 seconds; setup goes on by itself.",
            ),
            &["dim-label"],
            true,
        ));
        stack.add_named(
            &page(
                t,
                1,
                ("alp:lockO", Tone::Lime),
                &t.t("lockp.title"),
                &t.t("lockp.sub"),
                &[
                    lock.root.upcast_ref(),
                    protect_wait.upcast_ref(),
                    protect_nav.upcast_ref(),
                ],
                crate::style::SETUP_W,
            ),
            Some(PAGES[7]),
        );

        // "Ready to set up" (UX strategy 0.2.89, owner 2026-12-12): every
        // answer in words, nothing written or erased before its button.
        let summary_rows = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(5))
            .build();
        let summary_go = main_button("go-next-symbolic", &t.t("common.continue"));
        let summary_back = style::button("go-previous-symbolic", &t.t("common.back"), &["pill"]);
        let summary_warn = style::Note::new("bad", "");
        let summary_slide = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, 0.0, 100.0, 1.0);
        style::hold_to_confirm(&summary_slide);
        summary_slide.set_draw_value(false);
        summary_slide.set_visible(false);
        let summary_slide_hint = style::text(
            &text(t, "summary.slide", "Slide to the end to erase these disks."),
            &["dim-label", "caption"],
            true,
        );
        summary_slide_hint.set_visible(false);
        let summary_nav = gtk4::Box::builder()
            .spacing(style::px(12))
            .css_classes(["pin"])
            .build();
        summary_nav.append(&summary_back);
        summary_nav.append(&gtk4::Box::builder().hexpand(true).build());
        let summary_why = style::text(&t.t("summary.why"), &["dim-label"], false);
        summary_why.set_wrap(false);
        summary_why.set_valign(gtk4::Align::Center);
        summary_nav.append(&summary_why);
        summary_nav.append(&summary_go);
        let summary_ready = summary::ready(t, 16);
        summary_ready.add_css_class("ready-big");
        summary_ready.set_halign(gtk4::Align::Center);
        stack.add_named(
            &page(
                t,
                1,
                ("", Tone::Ok),
                &t.t("summary.title"),
                &t.t("summary.sub"),
                &[
                    summary_rows.upcast_ref(),
                    summary_warn.root.upcast_ref(),
                    summary_slide.upcast_ref(),
                    summary_slide_hint.upcast_ref(),
                    summary_nav.upcast_ref(),
                ],
                SUMMARY_W,
            ),
            Some(PAGES[8]),
        );
        // READY over the title, in place of a picture.
        if let Some(head) = stack
            .child_by_name(PAGES[8])
            .and_then(|p| style::find_class(&p, "title-1"))
            .and_then(|l| l.parent())
            .and_downcast::<gtk4::Box>()
        {
            head.prepend(&summary_ready);
            if let Some(l) = style::find_class(head.upcast_ref(), "lead") {
                l.add_css_class("hl");
                l.set_halign(gtk4::Align::Center);
            }
        }

        // 2. Archive being made.
        let ms = milestones::Milestones::new(
            &["build.disk", "build.os", "build.archive", "build.gallery"].map(|k| t.t(k)),
        );
        let pool_line = style::Note::new("", "");
        let pool_retry = main_button("view-refresh-symbolic", &t.t("common.tryagain"));
        pool_retry.set_visible(false);
        let pool_cancel = gtk4::Button::builder()
            .label(t.t("common.cancel"))
            .css_classes(["pill", "pin"])
            .halign(gtk4::Align::Center)
            .visible(false)
            .build();
        let pool_why = why_line(t, "setup.noback.making", "");
        pool_why.set_visible(false);
        stack.add_named(
            &page(
                t,
                2,
                ("", Tone::Teal),
                &t.t("build.title"),
                &t.t("build.sub"),
                &[
                    ms.root.upcast_ref(),
                    pool_line.root.upcast_ref(),
                    restore.without_go[2].upcast_ref(),
                    pool_retry.upcast_ref(),
                    pool_cancel.upcast_ref(),
                    style::with_more(&pool_why).upcast_ref(),
                ],
                crate::style::SETUP_W,
            ),
            Some(PAGES[1]),
        );

        // 2b. An old archive opened again: its recovery words.
        let (sheet, words) = word_sheet(t);
        let pp_on = gtk4::CheckButton::builder()
            .label(text(
                t,
                "reopen.pp.on",
                "My archive also has an extra passphrase (Strong protection)",
            ))
            .build();
        let pp = gtk4::PasswordEntry::builder()
            .show_peek_icon(true)
            .hexpand(true)
            .build();
        let pp_field = style::field(&text(t, "reopen.pp", "Extra passphrase"), &pp);
        pp_field.set_visible(false);
        {
            let f = pp_field.clone();
            let e = pp.clone();
            pp_on.connect_toggled(move |c| {
                f.set_visible(c.is_active());
                if c.is_active() {
                    e.grab_focus();
                } else {
                    e.set_text("");
                }
            });
        }
        let words_form = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(14))
            .build();
        words_form.append(&sheet);
        words_form.append(&pp_on);
        words_form.append(&pp_field);
        let words_go = main_button("go-next-symbolic", &t.t("restore.go"));
        let words_note = style::Note::new(
            "",
            &text(
                t,
                "restore.note",
                "Nothing on the disks changes until your password or your words are right.",
            ),
        );
        words_form.prepend(&restore.words_intro);

        let words_foot = style::Note::new(
            "pencil",
            &text(
                t,
                "reopen.foot",
                "Lost the words? Without them nobody can open this archive, not even us. You can restart and install again without this disk.",
            ),
        );
        let _ = restore.foot.set(words_foot.root.clone().upcast());
        let _ = restore.why.set(
            why_line(
                t,
                "setup.noback.reopen",
                "No way back from here: ALP-OS is already installed with this disk kept, and your ALP-OS Password is saved.",
            )
            .upcast(),
        );
        stack.add_named(
            &page(
                t,
                2,
                ("alp:recov", Tone::Warn),
                &text(t, "restore.title", "Restore your ALP-Archive"),
                &text(
                    t,
                    "restore.sub",
                    "Open it with your ALP-OS Password or your 12 recovery words.",
                ),
                &[
                    restore.tabs.upcast_ref(),
                    restore.pw_box.upcast_ref(),
                    restore.steps.upcast_ref(),
                    words_form.upcast_ref(),
                    words_note.root.upcast_ref(),
                    restore.without_go[0].upcast_ref(),
                    words_foot.root.upcast_ref(),
                    restore.why.get().expect("set above"),
                    foot(Some(&restore.back), &[&words_go]).upcast_ref(),
                ],
                crate::style::SETUP_W,
            ),
            Some(PAGES[6]),
        );

        if let Some(h) = stack
            .child_by_name(PAGES[6])
            .and_then(|p| style::find_class(&p, "hero-badge"))
        {
            h.add_css_class("gold");
        }

        // 2c. Restored, and 2d. could not be restored (demo 0.28).
        let done_phones = answer_row(
            "alp:phone",
            Tone::Blue,
            &t.t("restored.phones.head"),
            &t.t("restored.phones"),
        );
        let done_where = answer_row(
            "alp:usb",
            Tone::Violet,
            &t.t("restored.where.head"),
            &t.t("restored.where"),
        );
        stack.add_named(
            &page(
                t,
                2,
                ("alp:check", Tone::Ok),
                &text(t, "restored.title", "Your ALP-Archive is restored"),
                &text(
                    t,
                    "restored.sub",
                    "Everything came back: your photos and your files.",
                ),
                &[
                    narrow(&[&restore.done_pw, &done_phones, &done_where], 640).upcast_ref(),
                    foot(None, &[&restore.done_go]).upcast_ref(),
                ],
                crate::style::SETUP_W,
            ),
            Some(PAGES[9]),
        );
        let fail_check = summary::chip(
            &text(
                t,
                "restorefail.check",
                "Check that the hard disk's cable is firmly plugged in, then click Try again.",
            ),
            Tone::Bad,
        );
        fail_check.set_accessible_role(gtk4::AccessibleRole::Label);
        fail_check.set_halign(gtk4::Align::Center);
        fail_check.set_wrap(true);
        fail_check.set_justify(gtk4::Justification::Center);
        fail_check.set_margin_top(style::px(4));
        stack.add_named(
            &page(
                t,
                2,
                ("alp:warn", Tone::Bad),
                &text(
                    t,
                    "restorefail.title",
                    "We couldn't restore your ALP-Archive",
                ),
                &text(t, "restorefail.sub", "Nothing was deleted."),
                &[
                    restore.fail_line.root.upcast_ref(),
                    restore.without_go[1].upcast_ref(),
                    fail_check.upcast_ref(),
                    foot(None, &[&restore.fail_retry]).upcast_ref(),
                ],
                crate::style::SETUP_W,
            ),
            Some(PAGES[10]),
        );
        // 2e. Opened with the words: "Do you remember your ALP-OS
        // Password?" (demo 0.28 `rpw`; owner 2026-12-22: right away, and a
        // new one is a must when it is forgotten).
        stack.add_named(
            &page(
                t,
                2,
                ("alp:pwd", Tone::Blue),
                &text(t, "rpw.title", "Do you remember your ALP-OS Password?"),
                &text(
                    t,
                    "rpw.sub",
                    "You opened the archive with your recovery words.",
                ),
                &[
                    restore.remember.upcast_ref(),
                    restore.rpw_old_box.upcast_ref(),
                    restore.rpw_new_box.upcast_ref(),
                    restore.rpw_note.root.upcast_ref(),
                    foot(Some(&restore.rpw_back), &[&restore.rpw_go]).upcast_ref(),
                ],
                crate::style::SETUP_W,
            ),
            Some(PAGES[11]),
        );

        // 3. Recovery code: the password, then the words on a "paper".
        let rec_pw = gtk4::PasswordEntry::builder()
            .show_peek_icon(true)
            .hexpand(true)
            .build();
        let rec_make = main_button("view-reveal-symbolic", &t.t("recovery.show"));
        let rec_ask = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(18))
            .build();
        rec_ask.append(&style::field(&t.t("pw.label"), &rec_pw));
        let rec_what = style::Note::new("", &t.t("recovery.what"));
        let (rec_paper, rec_words) = paper(t);
        rec_paper.set_visible(false);
        let rec_keep = style::pill("alp:warn", &t.t("words.keep"), Tone::Warn);
        rec_keep.root.set_halign(gtk4::Align::Center);
        rec_keep.root.add_css_class("words-keep");
        rec_keep.root.set_visible(false);
        let rec_saved = main_button("go-next-symbolic", &t.t("words.saved"));
        rec_saved.set_visible(false);
        let rec_nav = gtk4::Box::builder().css_classes(["pin"]).build();
        rec_nav.append(&gtk4::Box::builder().hexpand(true).build());
        rec_nav.append(&rec_make);
        rec_nav.append(&rec_saved);
        // "Set up later": a quiet link with what it means (UX review
        // 0.2.86, P1 setup 8).
        let rec_later = gtk4::Button::builder()
            .label(t.t("common.later"))
            .css_classes(["flat", "quiet-link"])
            .halign(gtk4::Align::Center)
            .build();
        let rec_later_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(2))
            .css_classes(["pin"])
            .visible(false)
            .build();
        rec_later_box.append(&rec_later);
        rec_later_box.append(&style::text(
            &text(
                t,
                "recovery.later.line",
                "Without the words, a forgotten password means lost photos.",
            ),
            &["dim-label", "caption"],
            true,
        ));
        let rec_note = style::Note::new("bad", "");
        let rec_why = why_line(
            t,
            "setup.noback.words",
            "No way back from here: your archive is already made and locked, and these words are its spare key. Write them down before you go on.",
        );
        stack.add_named(
            &page(
                t,
                3,
                ("alp:rcode", Tone::Blue),
                &t.t("words.title"),
                &t.t("words.sub"),
                &[
                    rec_what.root.upcast_ref(),
                    rec_ask.upcast_ref(),
                    rec_paper.upcast_ref(),
                    rec_keep.root.upcast_ref(),
                    rec_note.root.upcast_ref(),
                    rec_nav.upcast_ref(),
                    rec_later_box.upcast_ref(),
                    rec_why.upcast_ref(),
                ],
                crate::style::SETUP_W,
            ),
            Some(PAGES[2]),
        );

        // Three words typed back.
        let confirm_labels: [gtk4::Label; 3] = std::array::from_fn(|_| {
            gtk4::Label::builder()
                .css_classes(["field-label"])
                .xalign(0.0)
                .build()
        });
        let confirm_entries: [gtk4::Entry; 3] = std::array::from_fn(|_| {
            gtk4::Entry::builder()
                .hexpand(true)
                .input_purpose(gtk4::InputPurpose::FreeForm)
                .input_hints(gtk4::InputHints::NO_SPELLCHECK | gtk4::InputHints::LOWERCASE)
                .build()
        });
        let confirm_go = main_button("go-next-symbolic", &t.t("recovery.confirm.go"));
        // Back shows the same words again (nothing is made twice).
        let confirm_back = style::button("go-previous-symbolic", &t.t("check.back"), &["pill"]);
        let confirm_nav = gtk4::Box::builder()
            .spacing(style::px(12))
            .css_classes(["pin"])
            .build();
        confirm_nav.append(&confirm_back);
        confirm_nav.append(&gtk4::Box::builder().hexpand(true).build());
        confirm_nav.append(&confirm_go);
        // The check is mandatory (owner 2026-12-13, 0.3): no skip button.
        let confirm_note = style::Note::new("bad", "");
        let grid = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(5))
            .build();
        for i in 0..3 {
            confirm_labels[i].set_mnemonic_widget(Some(&confirm_entries[i]));
            confirm_entries[i].update_relation(&[gtk4::accessible::Relation::LabelledBy(&[
                confirm_labels[i].upcast_ref(),
            ])]);
            confirm_entries[i].set_margin_bottom(style::px(8));
            grid.append(&confirm_labels[i]);
            grid.append(&confirm_entries[i]);
        }
        stack.add_named(
            &page(
                t,
                3,
                ("", Tone::Warn),
                &t.t("check.title"),
                &t.t("check.sub"),
                &[
                    grid.upcast_ref(),
                    confirm_note.root.upcast_ref(),
                    confirm_nav.upcast_ref(),
                ],
                crate::style::SETUP_W,
            ),
            Some(PAGES[3]),
        );

        // 4. Phone, then finish.
        // "All ready! Connect a phone?" with Connect, and Skip as a quiet
        // link (setup v3, ADR 0034; UX review 0.2.86, P1 setup 10).
        // As in demo 0.28: ALL SET UP, set up phone backup or skip; then
        // WELCOME HOME! and Open Home.
        let phone_connect = main_button("go-next-symbolic", &t.t("phone.step.go"));
        let finish = gtk4::Button::builder()
            .label(t.t("phone.step.later"))
            // A real button, not a link (UX gate 0.2.89 pass 6).
            .css_classes(["pill"])
            .build();
        let phone_note = style::Note::new("bad", "");
        let phone_row = answer_row(
            "alp:phone",
            Tone::Blue,
            &t.t("phone.step.row"),
            &t.t("phone.step.row.d"),
        );
        let phone_wait = style::Note::new("warn", "");
        let phone_ok = style::Note::new("ok", "");
        let phone_done = main_button("go-next-symbolic", &t.t("common.continue"));
        phone_done.set_visible(false);
        let phone_nav = gtk4::Box::builder()
            .spacing(style::px(12))
            .css_classes(["pin"])
            .build();
        phone_nav.append(&gtk4::Box::builder().hexpand(true).build());
        phone_nav.append(&finish);
        phone_nav.append(&phone_connect);
        phone_nav.append(&phone_done);
        let phone_advanced = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        stack.add_named(
            &page(
                t,
                4,
                ("alp:check", Tone::Ok),
                &t.t("phone.step.title"),
                &t.t("phone.step.sub"),
                &[
                    narrow(&[&phone_row], 600).upcast_ref(),
                    phone_wait.root.upcast_ref(),
                    phone_ok.root.upcast_ref(),
                    why_line(
                        t,
                        "setup.noback.phone",
                        "No way back from here: your archive is set up. You can connect a phone now or later.",
                    )
                    .upcast_ref(),
                    phone_note.root.upcast_ref(),
                    phone_advanced.upcast_ref(),
                    phone_nav.upcast_ref(),
                ],
                crate::style::SETUP_W,
            ),
            Some(PAGES[4]),
        );
        let home_go = main_button("go-next-symbolic", &t.t("home.open"));
        let home_nav = gtk4::Box::builder().css_classes(["pin"]).build();
        home_nav.append(&gtk4::Box::builder().hexpand(true).build());
        home_nav.append(&home_go);
        let home_more = style::text(&t.t("welcomehome.more"), &["heading", "home-more"], true);
        let home_enc = style::LockPill::new(t);
        home_enc.root.set_halign(gtk4::Align::Center);
        home_enc.root.set_margin_top(style::px(14));
        let home_gallery = summary::chip(&t.t("welcomehome.gallery"), Tone::Warn);
        home_gallery.set_halign(gtk4::Align::Center);
        let home_note = style::Note::new("bad", "");
        stack.add_named(
            &page(
                t,
                4,
                ("alp:check", Tone::Ok),
                &t.t("welcomehome.title"),
                &t.t("welcomehome.sub"),
                &[
                    home_more.upcast_ref(),
                    home_enc.root.upcast_ref(),
                    home_gallery.upcast_ref(),
                    home_note.root.upcast_ref(),
                    home_nav.upcast_ref(),
                ],
                crate::style::SETUP_W,
            ),
            Some(PAGES[12]),
        );
        // A round picture on the pages that say something is done, and the
        // large words of the last two.
        for (name, whole) in [(PAGES[4], 110), (PAGES[12], 120), (PAGES[9], 100)] {
            let Some(p) = stack.child_by_name(name) else {
                continue;
            };
            if let Some(i) = style::find_class(&p, "hero-badge").and_downcast::<gtk4::Image>() {
                i.add_css_class("round");
                style::hero_resize(&i, whole * 3 / 5, whole);
            }
            if whole > 100
                && let Some(l) = style::find_class(&p, "title-1")
            {
                l.add_css_class("welcome-big");
            }
        }

        // Installed from this stick: remove it, then restart.
        let restart = main_button("system-reboot-symbolic", &t.t("power.restart.yes"));
        stack.add_named(
            &style::scroll(&style::panel(
                &[
                    style::hero("object-select-symbolic", Tone::Ok).upcast_ref(),
                    style::text(
                        &text(t, "setup.installed.title", "ALPArchive is installed"),
                        &["title-1"],
                        true,
                    )
                    .upcast_ref(),
                    style::text(
                        &text(
                            t,
                            "setup.installed.sub",
                            "Remove the USB stick, then restart. Setup goes on from the computer's own disk.",
                        ),
                        &["lead"],
                        true,
                    )
                    .upcast_ref(),
                    restart.upcast_ref(),
                    style::with_more(&why_line(
                        t,
                        "setup.noback.installed",
                        "ALP-OS is already installed on this computer's disk, so the earlier steps cannot be changed here. To start over, install again from the USB stick.",
                    ))
                    .upcast_ref(),
                ],
                crate::style::SETUP_W,
            )),
            Some(PAGES[5]),
        );
        {
            let tx = tx.clone();
            restart.connect_clicked(move |_| {
                let _ = tx.send(Msg::PowerStart(true));
            });
        }

        let ui = Rc::new(SetupUi {
            name,
            named: Cell::new(false),
            encrypt: Cell::new(None),
            place: Cell::new(true),
            held: RefCell::new(None),
            chosen: RefCell::new(None),
            sending: Cell::new(false),
            pw_out: Cell::new(None),
            pw_answered: Cell::new(None),
            no_pw: Cell::new(false),
            system: RefCell::new(None),
            installing: Cell::new(false),
            prep_sent: Cell::new(false),
            prep_refused: Cell::new(false),
            finish_sent: Cell::new(false),
            finish_failed: Cell::new(false),
            install_words: Cell::new(false),
            install_back: Cell::new(false),
            show_install_photos: RefCell::new(None),
            back_to_system: RefCell::new(None),
            back_to_cards: RefCell::new(None),
            open_ways: RefCell::new(None),
            show_where_pre: RefCell::new(None),
            choose: Cell::new(false),
            show_disks: RefCell::new(None),
            after_password: RefCell::new(None),
            on_forget: RefCell::new(None),
            lock: lock.clone(),
            lock_view: Cell::new(LockView::Choose),
            pw_form: pw_form.clone(),
            pw_set_box: pw_set_box.clone(),
            pw_set_label,
            pw_none_box: pw_none_box.clone(),
            pw_none_slide: pw_none_slide.clone(),
            protect_go: protect_go.clone(),
            protect_nav: protect_nav.clone(),
            summary_rows,
            summary_change: RefCell::new(None),
            open_early: RefCell::new(None),
            net_words: RefCell::new(String::new()),
            summary_why,
            summary_go: summary_go.clone(),
            summary_back: summary_back.clone(),
            summary_warn,
            summary_slide: summary_slide.clone(),
            summary_slide_hint,
            protect_wait,
            protect_spin,
            back: std::cell::RefCell::new(None),
            texts: texts.clone(),
            client,
            tx,
            stack: stack.clone(),
            open,

            pw1,
            pw2,
            pw_go,
            pw_why,
            pw_note,
            ms,
            pool_line,
            pool_retry,
            pool_cancel,
            pool_why,
            pool_asked: Cell::new(false),
            words,
            words_form,
            pp_on,
            pp,
            words_go,
            restored_where: done_where,
            restored_phones: done_phones,
            home_more,
            words_note,
            words_busy: Cell::new(false),
            words_answered: Cell::new(false),
            rec_pw,
            rec_later_box: rec_later_box.clone(),
            rec_ask,
            rec_make,
            rec_what,
            rec_paper,
            rec_words,
            rec_keep,
            rec_saved,
            rec_note,
            rec_why,
            asked: Cell::new([0; 3]),
            confirm_labels,
            confirm_entries,
            confirm_go,
            confirm_note,
            phone_connect,
            phone_note,
            phone_wait,
            phone_ok,
            phone_done,
            phone_later: finish.clone(),
            home_go,
            home_enc,
            home_gallery,
            home_note,
            phone_advanced,
            open_install: std::cell::RefCell::new(None),
            show_where: std::cell::RefCell::new(None),
            kept_stick: Cell::new(false),
            stick_cards: Cell::new(false),
            setup_pw: Rc::new(std::cell::RefCell::new(None)),
            standalone: Cell::new(false),
            on_standalone_done: std::cell::RefCell::new(None),
            restore,
        });
        {
            let u = ui.clone();
            ui.pw_go.connect_clicked(move |_| {
                if setup::password_set(u.pw_choice()) {
                    // "Already set": on with the answers given.
                    u.next_question();
                } else {
                    u.set_password();
                }
            });
            let u = ui.clone();
            pw_change.connect_clicked(move |_| {
                u.held.borrow_mut().take();
                u.no_pw.set(false);
                u.sync_pw_page();
                u.pw1.grab_focus();
            });
            let u = ui.clone();
            pw_none_ask.connect_clicked(move |_| {
                u.pw_none_slide.set_value(0.0);
                u.pw_form.set_visible(false);
                u.pw_none_box.set_visible(true);
            });
            let u = ui.clone();
            pw_none_back.connect_clicked(move |_| u.sync_pw_page());
            let go = pw_none_go.clone();
            pw_none_slide.connect_value_changed(move |sl| go.set_sensitive(sl.value() >= 100.0));
            let u = ui.clone();
            pw_none_go.connect_clicked(move |_| u.choose_no_password());
            let u = ui.clone();
            protect_go.connect_clicked(move |_| {
                let enc = u.lock.encrypt.is_active();
                match setup::lock_next(u.lock_view.get(), enc) {
                    Some(next) => u.set_lock_view(next),
                    None => u.choose_encrypt(enc),
                }
            });
            let u = ui.clone();
            lock.understood.connect_clicked(move |_| {
                if u.lock_view.get() == LockView::Attention && u.lock.encrypt.is_active() {
                    u.choose_encrypt(true);
                }
            });
            let u = ui.clone();
            lock.unlocked.connect_clicked(move |_| {
                u.lock.open.set_active(true);
                u.set_lock_view(LockView::Choose);
            });
            let u = ui.clone();
            lock.encrypt.connect_toggled(move |_| u.sync_lock_head());
            let u = ui.clone();
            {
                let u = ui.clone();
                summary_go.connect_clicked(move |_| u.send_password());
            }
            {
                let u = ui.clone();
                *ui.summary_change.borrow_mut() = Some(Rc::new(move |c| u.change(c)));
            }
            {
                // The slide only counts at the very end.
                let u = ui.clone();
                summary_slide.connect_value_changed(move |s| {
                    let done = s.value() >= 100.0;
                    u.summary_go.set_sensitive(done);
                    u.summary_why.set_visible(!done);
                });
            }
            {
                let u = ui.clone();
                summary_back.connect_clicked(move |_| {
                    // One question back; the password stays "already set"
                    // with Change.
                    u.show_page(PwPage::Password);
                });
            }
            protect_back.connect_clicked(move |_| {
                // From "Pay Attention!" Back is the two cards again.
                if let Some(prev) = setup::lock_back(u.lock_view.get()) {
                    u.set_lock_view(prev);
                    return;
                }
                // One question back: the photos' place as it was asked (the
                // stick's cards, the install pages), else the step before.
                u.encrypt.set(None);
                u.back_to_place();
            });
            {
                let u = ui.clone();
                name_go.connect_clicked(move |_| u.set_name());
                let go = name_go.clone();
                ui.name.connect_activate(move |_| style::press_main(&go));
                let u = ui.clone();
                name_back.connect_clicked(move |_| u.back_to_lock());
            }
            let u = ui.clone();
            pw_back.connect_clicked(move |_| {
                if u.sending.get() {
                    return;
                }
                if u.asks_name() {
                    u.pw_note.set("");
                    u.named.set(false);
                    u.show_page(PwPage::Name);
                    return;
                }
                u.back_to_lock();
            });
            let u = ui.clone();
            ui.pw2
                .connect_activate(move |_| style::press_main(&u.pw_go));
            // The last button is never pressed by Enter in a field.
            style::mark_guarded(&ui.summary_go);
            let p2 = ui.pw2.clone();
            ui.pw1.connect_activate(move |_| style::focus_next(&p2));
            // What was wrong with the last try (Enter in a field also tries)
            // goes once the person types again: walk of 0.2.94.
            for e in [&ui.pw1, &ui.pw2] {
                let u = ui.clone();
                e.connect_changed(move |e| {
                    if !e.text().is_empty() {
                        u.pw_note.set("");
                    }
                });
            }
            for e in [
                &ui.restore.rpw_old,
                &ui.restore.rpw_new1,
                &ui.restore.rpw_new2,
            ] {
                let u = ui.clone();
                e.connect_changed(move |e| {
                    if !e.text().is_empty() {
                        u.restore.rpw_note.set("");
                    }
                });
            }
            let u = ui.clone();
            ui.pool_retry.connect_clicked(move |_| {
                u.pool_retry.set_visible(false);
                if u.finish_failed.replace(false) {
                    u.finish_sent.set(false);
                    u.show_prep(&setup::Prep::Ready);
                } else if u.install_back.replace(false) {
                    u.install_retry();
                } else {
                    u.start_pool();
                }
            });
            let u = ui.clone();
            ui.pool_cancel.connect_clicked(move |b| {
                b.set_sensitive(false);
                b.set_label(&u.texts.t("progress.cancelling"));
                u.call(|c| SetupMsg::Cancelled(c.post("live/archive/cancel", &json!({}))));
            });
            let u = ui.clone();
            ui.words_go.connect_clicked(move |_| u.reopen());
            if let Some(last) = ui.words.last() {
                let u = ui.clone();
                last.connect_activate(move |_| u.reopen());
            }
            let u = ui.clone();
            ui.pp.connect_activate(move |_| u.reopen());
            // ADR 0041: the restore page's tabs, the password page's
            // "remember?" question, and the end pages.
            let u = ui.clone();
            ui.restore.pw.connect_activate(move |_| u.reopen());
            let u = ui.clone();
            ui.restore.tab_pw.connect_toggled(move |b| {
                if b.is_active() {
                    u.restore_tab(alp_screen::restore_view::Tab::Password);
                }
            });
            let u = ui.clone();
            ui.restore.tab_words.connect_toggled(move |b| {
                if b.is_active() {
                    u.restore_tab(alp_screen::restore_view::Tab::Words);
                }
            });
            let u = ui.clone();
            ui.restore.remember_yes.connect_toggled(move |b| {
                if b.is_active() {
                    u.restore.remembers.set(Some(true));
                    u.sync_rpw();
                }
            });
            let u = ui.clone();
            ui.restore.remember_no.connect_toggled(move |b| {
                if b.is_active() {
                    u.restore.remembers.set(Some(false));
                    u.sync_rpw();
                }
            });
            let u = ui.clone();
            ui.restore.rpw_go.connect_clicked(move |_| u.rpw_continue());
            for e in [&ui.restore.rpw_old, &ui.restore.rpw_new2] {
                let u = ui.clone();
                e.connect_activate(move |_| u.rpw_continue());
            }
            {
                let u = ui.clone();
                let (a, b, go) = (
                    ui.restore.rpw_new1.clone(),
                    ui.restore.rpw_new2.clone(),
                    ui.restore.rpw_go.clone(),
                );
                let tick = move || {
                    if u.restore.remembers.get() == Some(false) {
                        let c = alp_screen::password_rules::check(&a.text(), &b.text());
                        go.set_sensitive(c.ok());
                    }
                };
                let t2 = tick.clone();
                {
                    let u = ui.clone();
                    ui.restore.rpw_old.connect_changed(move |e| {
                        if u.restore.remembers.get() != Some(false) && !u.words_busy.get() {
                            u.restore.rpw_go.set_sensitive(!e.text().is_empty());
                        }
                    });
                }
                ui.restore.rpw_new1.connect_changed(move |_| tick());
                ui.restore.rpw_new2.connect_changed(move |_| t2());
            }
            // The rpw page's Back: the restore page again, words kept.
            let u = ui.clone();
            ui.restore.rpw_back.connect_clicked(move |_| {
                if u.words_busy.get() || !u.restore.pre.get() {
                    return;
                }
                u.restore.wipe_rpw();
                u.restore.tab.set(alp_screen::restore_view::Tab::Words);
                u.show_restore_form(true);
                u.restore.back.set_visible(true);
                u.words_note.set("");
                u.stack.set_visible_child_name(PAGES[6]);
            });
            // Before any password (the stick's cards): Back to the cards.
            let u = ui.clone();
            ui.restore.back.connect_clicked(move |_| {
                if u.words_busy.get() {
                    return;
                }
                u.forget_answers();
                u.wipe_typed();
                let hook = u.back_to_cards.borrow().clone();
                if let Some(f) = hook {
                    f();
                }
            });
            let u = ui.clone();
            ui.restore.done_go.connect_clicked(move |_| {
                u.restore.acked.set(true);
                // The next state read shows the step after the restore.
                u.restore.done_go.set_sensitive(false);
            });
            let u = ui.clone();
            ui.restore.without_go[0].connect_clicked(move |_| {
                let held = u.restore.without_held.borrow_mut().take();
                u.restore.no_offer();
                u.restore.without_lost.set(true);
                if let Some((answer, tab, pw)) = held {
                    u.words_note.set("");
                    u.tested_old(Ok(answer), tab, pw);
                }
            });
            let u = ui.clone();
            ui.restore.without_go[1].connect_clicked(move |_| {
                u.restore.without_lost.set(true);
                u.restore.fail_retry.emit_clicked();
            });
            let u = ui.clone();
            ui.restore.without_go[2].connect_clicked(move |_| {
                u.restore.no_offer();
                u.restore.without_lost.set(true);
                u.pool_retry.emit_clicked();
            });
            let u = ui.clone();
            ui.restore.fail_retry.connect_clicked(move |_| {
                u.restore.no_offer();
                u.words_answered.set(true);
                u.show_restore_form(true);
                u.stack.set_visible_child_name(PAGES[6]);
                u.reopen();
            });
            let u = ui.clone();
            ui.rec_make.connect_clicked(move |_| u.make_recovery());
            let u = ui.clone();
            ui.rec_pw.connect_activate(move |_| u.make_recovery());
            let u = ui.clone();
            ui.rec_saved.connect_clicked(move |_| u.ask_words());
            let u = ui.clone();
            rec_later.connect_clicked(move |_| {
                if u.standalone.get() {
                    u.leave_standalone(true);
                    return;
                }
                u.call(|c| {
                    SetupMsg::Saved(
                        c.post("live/setup/progress", &json!({"skipped": ["recovery"]})),
                    )
                })
            });
            let u = ui.clone();
            ui.confirm_go.connect_clicked(move |_| u.commit_words());
            // Enter goes to the next word, and checks after the last one.
            for i in 0..3 {
                let u = ui.clone();
                ui.confirm_entries[i].connect_activate(move |_| {
                    match u.confirm_entries.get(i + 1) {
                        Some(next) => {
                            next.grab_focus();
                        }
                        None => u.commit_words(),
                    }
                });
            }
            let u = ui.clone();
            confirm_back.connect_clicked(move |_| u.stack.set_visible_child_name(PAGES[2]));
            let u = ui.clone();
            finish.connect_clicked(move |_| u.welcome_home());
            let u = ui.clone();
            ui.phone_done.connect_clicked(move |_| u.welcome_home());
            let u = ui.clone();
            ui.home_go.connect_clicked(move |b| {
                b.set_sensitive(false);
                u.home_note.set("");
                u.call(|c| SetupMsg::Saved(c.post("live/setup/finish", &json!({}))))
            });
        }
        ui
    }

    fn call(&self, f: impl FnOnce(&Client) -> SetupMsg + Send + 'static) {
        let (c, tx) = (self.client.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Setup(f(&c)));
        });
    }

    fn set_password(&self) {
        let (a, b) = (
            Zeroizing::new(self.pw1.text().to_string()),
            Zeroizing::new(self.pw2.text().to_string()),
        );
        if a.chars().count() < 8 {
            self.pw_note.say("bad", &self.texts.t("pw.hint.short"));
            return;
        }
        if a != b {
            self.pw_note.say("bad", &self.texts.t("pw.mismatch"));
            return;
        }
        self.pw1.set_text("");
        self.pw2.set_text("");
        self.pw_note.set("");
        *self.held.borrow_mut() = Some(a);
        self.no_pw.set(false);
        self.next_question();
    }

    /// The name typed; "Continue" is only for one that holds a letter.
    fn set_name(&self) {
        if self.name.text().trim().is_empty() {
            return;
        }
        self.named.set(true);
        self.next_question();
    }

    /// A new archive is named; an old one that is opened again keeps its
    /// own name.
    fn asks_name(&self) -> bool {
        let chosen = self.chosen.borrow().clone();
        match &chosen {
            Some(Pick::Card(c)) => !c.reopen,
            Some(Pick::Disks(d)) => d.choice.get("reopen").is_none(),
            _ => !self.restore.auto.get(),
        }
    }

    /// The name sent with the setup (`null`: none was asked).
    fn new_name(&self) -> Value {
        if self.named.get() && self.asks_name() {
            json!(self.name.text().trim())
        } else {
            Value::Null
        }
    }

    /// Back from the name or the password: the lock question, asked again
    /// (demo 0.28). A restore has none (its answer comes from the old
    /// archive and must stay, review B1): back to where the archive goes.
    fn back_to_lock(&self) {
        if self.restore_card() {
            self.back_to_place();
        } else {
            self.pw_note.set("");
            self.encrypt.set(None);
            self.show_page(PwPage::Protect);
        }
    }

    /// Back to where the archive goes (asked again, its plan must be
    /// fresh); without that question, the step before.
    fn back_to_place(&self) {
        if self.stick_cards.get() {
            // Picked on a card: the picture of it, then the cards.
            self.chosen.borrow_mut().take();
            self.pw_note.set("");
            self.stack.set_visible_child_name("install");
        } else if self.asks_place() {
            self.chosen.borrow_mut().take();
            self.pw_note.set("");
            self.show_page(PwPage::Where);
        } else {
            self.back_before_place();
        }
    }

    /// Whether this setup asks where the archive goes (running from the
    /// stick, installing, or an installed system choosing its disks).
    fn asks_place(&self) -> bool {
        self.system.borrow().is_some() || self.place.get() || self.choose.get()
    }

    /// The next question (demo 0.28): where the archive goes, encrypt or
    /// keep open, the archive's name, the ALP-OS Password, then the
    /// summary. A question answered before (a retry after an error) is not
    /// asked again.
    fn next_question(&self) {
        let chosen = self.chosen.borrow().clone();
        let has_pw = self.held.borrow().is_some() || self.no_pw.get();
        if chosen.is_none() && self.asks_place() {
            self.show_page(PwPage::Where);
        } else if self.encrypt.get().is_none() {
            // Also for the whole disk: encryption is only ever the
            // person's own choice, unlocked by default (owner 2026-12-12,
            // real-computer test: the whole disk chose encryption by itself).
            self.show_page(PwPage::Protect);
        } else if self.asks_name() && !self.named.get() {
            self.show_page(PwPage::Name);
        } else if !has_pw {
            self.show_page(PwPage::Password);
        } else {
            self.show_page(PwPage::Summary);
        }
    }

    /// The Where page's answer before the password is sent (`None`: Back).
    pub fn picked(&self, p: Option<Pick>) {
        match p {
            // Back from the first question of this step: the step before.
            None => self.back_before_place(),
            Some(p) => {
                *self.chosen.borrow_mut() = Some(p);
                self.next_question();
            }
        }
    }

    /// Back from the archive's place (or from the password when there is
    /// no place question): installing, to "Which disk?" with the answers
    /// kept; else the place step's choice open again.
    fn back_before_place(&self) {
        let installing = self.system.borrow().is_some();
        let to_system = self.back_to_system.borrow().clone();
        if installing && let Some(f) = to_system {
            self.chosen.borrow_mut().take();
            self.kept_stick.set(false);
            f();
            return;
        }
        self.forget_answers();
        self.kept_stick.set(false);
        let back = self.back.borrow().clone();
        if let Some(f) = back {
            f(self.place.get());
        }
    }

    /// The password page again (Back): the password answer stays and
    /// shows as "already set" with Change (setup v3); the photos are asked
    /// again after it (their plan must be fresh).
    fn back_to_password(&self) {
        self.chosen.borrow_mut().take();
        self.pw_note.set("");
        self.show_page(PwPage::Password);
    }

    /// The password answer on this screen.
    fn pw_choice(&self) -> setup::PwChoice {
        if self.no_pw.get() {
            setup::PwChoice::NoPassword
        } else if self.held.borrow().as_ref().is_some_and(|h| !h.is_empty()) {
            setup::PwChoice::Set
        } else {
            setup::PwChoice::Unset
        }
    }

    /// The password page for the answer given: the fields, or "already
    /// set" (or none chosen) with Change.
    fn sync_pw_page(&self) {
        let pw = self.pw_choice();
        let set = setup::password_set(pw);
        self.pw_none_box.set_visible(false);
        self.pw_form.set_visible(!set);
        self.pw_set_box.set_visible(set);
        let t = &self.texts;
        if pw == setup::PwChoice::NoPassword {
            self.pw_set_label.say(
                "warn",
                &text(t, "pw.none.chosen", "No system password (chosen)"),
            );
        } else {
            self.pw_set_label.say(
                "ok",
                &text(t, "pw.set.title", "System password already set"),
            );
        }
        let ok = set
            || alp_screen::password_rules::check(
                &Zeroizing::new(self.pw1.text().to_string()),
                &Zeroizing::new(self.pw2.text().to_string()),
            )
            .ok();
        self.pw_go.set_sensitive(ok);
        self.pw_why.set_visible(!ok);
    }

    /// "Continue without a password", confirmed with the slide: on with
    /// open files (encryption needs a password; an "encrypt" answer is
    /// cleared and the encrypt page says why).
    fn choose_no_password(&self) {
        self.no_pw.set(true);
        *self.held.borrow_mut() = Some(Zeroizing::new(String::new()));
        self.encrypt.set(setup::encrypt_after(
            setup::PwChoice::NoPassword,
            self.encrypt.get(),
        ));
        self.sync_pw_page();
        self.next_question();
    }

    /// The lock page for the disk picked: Encrypt greyed with the reason
    /// where it is not possible; unlocked every time the page opens.
    fn sync_protect(&self) {
        let pw_ok = setup::can_encrypt(self.pw_choice());
        // Owner 2026-12-12: encryption only on a whole disk that is erased
        // and prepared; a folder on a disk that keeps its files stays
        // unlocked.
        let whole = self.whole_disk();
        let can = pw_ok && whole;
        self.lock.encrypt.set_sensitive(can);
        let t = &self.texts;
        // A folder disk that encryption would erase first: said here, the
        // last page asks for the confirmation (owner, 0.2.92 test).
        let why = if !whole {
            t.t("lockp.whole")
        } else if can && self.folder_becomes_erase() {
            t.t("protect.erases")
        } else if !pw_ok {
            t.t("protect.needs_pw")
        } else if self.kept_stick.get() && self.system.borrow().is_none() {
            t.t("lockp.live")
        } else {
            String::new()
        };
        self.lock.reason.kind("warn");
        self.lock.reason.set(&why);
        self.lock.open.set_active(true);
        self.set_lock_view(LockView::Choose);
    }

    /// Shows the two cards or "Pay Attention!", with the head for it.
    fn set_lock_view(&self, view: LockView) {
        self.lock_view.set(view);
        self.lock.show(view);
        self.protect_go.set_visible(view == LockView::Choose);
        self.sync_lock_head();
        if let Some(p) = self.stack.child_by_name(PAGES[7]) {
            style::scroll_top(&p);
        }
        if view == LockView::Attention {
            self.lock.understood.grab_focus();
        } else {
            self.protect_go.grab_focus();
        }
    }

    /// The lock page's padlock (open or shut), title and lead.
    fn sync_lock_head(&self) {
        let Some(p) = self.stack.child_by_name(PAGES[7]) else {
            return;
        };
        let enc = self.lock.encrypt.is_active();
        if let Some(i) = style::find_class(&p, "hero-badge").and_downcast::<gtk4::Image>() {
            style::set_icon(&i, if enc { "alp:lockC" } else { "alp:lockO" });
            (if enc { Tone::Blue } else { Tone::Lime }).apply(&i);
        }
        let (title, lead) = match self.lock_view.get() {
            LockView::Choose => ("lockp.title", "lockp.sub"),
            LockView::Attention => ("lockp.att.title", "lockp.att.sub"),
        };
        if let Some(l) = style::find_class(&p, "title-1").and_downcast::<gtk4::Label>() {
            l.set_label(&self.texts.t(title));
        }
        if let Some(l) = style::find_class(&p, "lead").and_downcast::<gtk4::Label>() {
            l.set_label(&self.texts.t(lead));
            l.set_visible(true);
        }
    }

    /// A click on a done step's dot (owner, 2026-12-01), while nothing is
    /// saved yet: the answers from that step on are asked again (the
    /// typed password too, from the password step back). Returns the page
    /// the caller opens (Welcome, Network, the time zone or the place
    /// step, main.rs), or `None` when this module showed it.
    pub fn jump(&self, n: usize) -> Option<Jump> {
        if self.sending.get() {
            return None;
        }
        // The same numbers as [`page_step`].
        let place = BEFORE + usize::from(self.place.get());
        if n < place {
            self.forget_answers();
            self.kept_stick.set(false);
            return Some(early_jump(n));
        }
        if n == place && self.asks_place() {
            // The archive's place again; a typed password stays typed.
            self.chosen.borrow_mut().take();
            self.encrypt.set(None);
            self.no_pw.set(false);
            self.next_question();
        } else if n <= place + 1 && !self.restore_card() {
            self.encrypt.set(None);
            self.next_question();
        } else if n <= place + 2 {
            // The name, else the password (a restore has neither a name
            // nor a lock question).
            if self.asks_name() {
                self.named.set(false);
                self.show_page(PwPage::Name);
            } else {
                self.show_page(PwPage::Password);
            }
        }
        None
    }

    /// Forgets every answer of this setup (Back to the place step).
    fn forget_answers(&self) {
        self.held.borrow_mut().take();
        self.chosen.borrow_mut().take();
        self.encrypt.set(None);
        self.no_pw.set(false);
        self.named.set(false);
        self.name.set_text("");
        self.restore.remembers.set(None);
        self.restore.pre.set(false);
        self.restore.auto.set(false);
        self.restore.kept_old.set(false);
        self.restore.lost.set(false);
        self.restore.no_offer();
        self.restore.without_lost.set(false);
        self.restore.back.set_visible(false);
        if let Some(w) = self.restore.why.get() {
            w.set_visible(true);
        }
        let forget = self.on_forget.borrow_mut().take();
        if let Some(f) = &forget {
            f();
        }
        *self.on_forget.borrow_mut() = forget;
    }

    /// Sends the held password with the protection chosen; the password
    /// page shows the progress (and an error, to type it again).
    fn send_password(&self) {
        let Some(a) = self.held.borrow_mut().take() else {
            self.back_to_password();
            return;
        };
        if self.system.borrow().is_some() {
            self.start_install(a);
            return;
        }
        self.sending.set(true);
        self.pw_out.set(Some(std::time::Instant::now()));
        self.pw_answered.set(None);
        self.pw_go.set_sensitive(false);
        self.pw_note.set("");
        self.show_page(PwPage::Saving);
        let mut body = setup_body(&a, self.encrypt.get(), self.no_pw.get());
        body["archive_name"] = self.new_name();
        if body.get("protection").is_none() {
            // Kept for the Where page (the stick's encrypted folder can
            // then be reopened with it from another stick, ADR 0016).
            *self.setup_pw.borrow_mut() = Some(a.clone());
        }
        self.call(move |c| {
            let mut body = body;
            let r = c.post_slow("live/password/setup", &body);
            if let Some(Value::String(s)) = body.get_mut("password") {
                zeroize::Zeroize::zeroize(s);
            }
            SetupMsg::Password(r)
        });
    }

    /// Setup v3 (ADR 0034): the disk ALPArchive goes on was picked in the
    /// place step; on to the password page. Nothing is erased yet.
    pub fn install_picked(&self, system: String) {
        let same = self.system.borrow().as_deref() == Some(system.as_str());
        if !same {
            // Another disk: the photos (and their plan) are asked again;
            // the password and the encrypt answer stay.
            self.chosen.borrow_mut().take();
        }
        *self.system.borrow_mut() = Some(system);
        self.kept_stick.set(true);
        self.stick_cards.set(false);
        self.pw_note.set("");
        // 0.2.89 order: the photos' place next, then the password.
        self.next_question();
    }

    /// Setup v3, the loading page: the installer erases the confirmed
    /// disks (it plans again and refuses if anything changed); then the
    /// archive is prepared with the held password (still from the stick).
    fn start_install(&self, pw: Zeroizing<String>) {
        let Some(Pick::Disks(d)) = self.chosen.borrow().clone() else {
            *self.held.borrow_mut() = Some(pw);
            self.next_question();
            return;
        };
        *self.setup_pw.borrow_mut() = Some(pw);
        self.sending.set(true);
        self.installing.set(true);
        self.prep_sent.set(false);
        self.prep_refused.set(false);
        self.finish_sent.set(false);
        self.finish_failed.set(false);
        self.install_back.set(false);
        self.ms.show_row(1, true);
        self.ms.at(Some(0));
        self.ms.percent(None);
        self.show_loading();
        let mut body = d.choice.clone();
        body["confirm_erase"] = json!(d.erase);
        body["confirm_token"] = json!(d.token);
        body["archive_name"] = self.new_name();
        self.call(move |c| SetupMsg::InstallStarted(c.post("live/install/start", &body)));
    }

    /// "Setting up ALP-OS." (the pool page).
    fn show_loading(&self) {
        self.stack.set_visible_child_name(PAGES[1]);
    }

    /// Setup v3: the install stopped before anything was prepared (the
    /// disks changed, or it could not start): the photos question again
    /// with every other answer kept.
    fn install_stopped(&self, why: &str) {
        self.installing.set(false);
        self.sending.set(false);
        // The password stays held (setup_pw) until Back.
        self.chosen.borrow_mut().take();
        self.ms.at(None);
        self.ms.percent(None);
        self.pool_line.say("bad", why);
        style::set_button_text(&self.pool_retry, &text(&self.texts, "common.back", "Back"));
        self.install_back.set(true);
        self.pool_retry.set_visible(true);
        self.pool_cancel.set_visible(false);
        self.pool_why.set_visible(false);
    }

    /// The loading page after "Set up ALP-OS": Cancel while alpd can still
    /// stop the work, otherwise the words why going back is not possible
    /// ([`setup::leave_after`]); neither once it failed (its own button
    /// then says what to do).
    fn sync_pool_leave(&self, step: &Step, failed: bool) {
        use setup::Leave;
        let leave = setup::after_of(step, false).map(setup::leave_after);
        let cancel = leave == Some(Leave::Cancel) && !failed;
        if !cancel {
            self.pool_cancel.set_sensitive(true);
            self.pool_cancel.set_label(&self.texts.t("common.cancel"));
        }
        self.pool_cancel.set_visible(cancel);
        let why = match leave {
            Some(Leave::Cancel) => Some("setup.cancel.making"),
            Some(Leave::Stay(key)) => Some(key),
            _ => None,
        };
        if let Some(key) = why {
            self.pool_why.set_label(&self.texts.t(key));
        }
        self.pool_why.set_visible(why.is_some() && !failed);
    }

    /// The loading page's Back after a stop: the photos question again
    /// (the install stopped), or the place step (preparing failed: the
    /// install is done again from the start, after the same checks).
    fn install_retry(&self) {
        style::set_button_text(&self.pool_retry, &self.texts.t("common.tryagain"));
        self.pool_line.set("");
        let kept = (!self.prep_sent.get())
            .then(|| self.setup_pw.borrow_mut().take())
            .flatten();
        if let Some(pw) = kept {
            *self.held.borrow_mut() = Some(pw);
            self.next_question();
        } else {
            self.forget_answers();
            self.system.borrow_mut().take();
            self.kept_stick.set(false);
            self.prep_sent.set(false);
            self.prep_refused.set(false);
            let hook = self.open_install.borrow().clone();
            if let Some(f) = hook {
                f();
            }
        }
    }

    /// Setup v3: installed; prepare the archive with the held password and
    /// the protection chosen (sent once; the password then lives in alpd
    /// for the words and is wiped by `install/finish`).
    fn send_prepare(&self) {
        let Some(pw) = self.setup_pw.borrow_mut().take() else {
            return;
        };
        self.prep_sent.set(true);
        self.prep_refused.set(false);
        let body = setup_body(&pw, self.encrypt.get(), self.no_pw.get());
        let mut body = body;
        if body.get("protection").is_none() {
            body["protection"] = json!("password");
        }
        self.call(move |c| {
            let mut body = body;
            let r = c.post("live/install/prepare", &body);
            if let Some(Value::String(s)) = body.get_mut("password") {
                zeroize::Zeroize::zeroize(s);
            }
            SetupMsg::Prepared(r)
        });
    }

    /// Setup v3: the loading page for alpd's install and install session.
    fn show_prep(&self, prep: &setup::Prep) -> &'static str {
        use setup::Prep;
        let t = &self.texts;
        match prep {
            Prep::Installing { percent, .. } => {
                self.show_loading();
                self.ms.show_row(1, true);
                // Before the first percent the disk is being prepared.
                self.ms.at(Some(usize::from(*percent > 0)));
                self.ms.percent((*percent > 0).then_some(*percent));
                self.pool_line.set("");
            }
            // The end of the install failed: that and "Try again" stay.
            Prep::Ready if self.finish_failed.get() => self.show_loading(),
            // alpd refused to prepare: that and "Back" stay.
            Prep::Start if self.prep_refused.get() => self.show_loading(),
            Prep::Start | Prep::Running(_) | Prep::Ready => {
                self.show_loading();
                self.ms.show_row(1, true);
                self.ms.at(Some(2));
                self.ms.percent(None);
                self.pool_line.set("");
                if *prep == Prep::Start && !self.prep_sent.get() {
                    if self.setup_pw.borrow().is_some() {
                        self.send_prepare();
                    } else {
                        // The screen restarted after the install: the
                        // password is gone (it is never written down).
                        self.ms.at(None);
                        self.pool_line.say(
                            "bad",
                            &text(
                                t,
                                "setup.prep.lost",
                                "Setup was interrupted before your archive was prepared. Please install again; the same disks are erased again first.",
                            ),
                        );
                        style::set_button_text(&self.pool_retry, &text(t, "common.back", "Back"));
                        self.install_back.set(true);
                        self.pool_retry.set_visible(true);
                        self.pool_why.set_visible(false);
                    }
                }
                if *prep == Prep::Ready && !self.finish_sent.get() {
                    self.finish_sent.set(true);
                    self.call(|c| {
                        SetupMsg::InstallFinished(c.post("live/install/finish", &json!({})))
                    });
                }
            }
            Prep::Failed(why) => {
                self.show_loading();
                self.ms.at(None);
                self.ms.percent(None);
                self.pool_line.say("bad", why);
                if !self.pool_retry.is_visible() {
                    style::set_button_text(&self.pool_retry, &text(t, "common.back", "Back"));
                    self.install_back.set(true);
                    self.pool_retry.set_visible(true);
                }
            }
            Prep::Words => {
                self.install_words.set(true);
                if !self.rec_paper.is_visible() && self.rec_make.is_sensitive() {
                    self.make_recovery();
                }
                return PAGES[2];
            }
        }
        PAGES[1]
    }

    /// "Keep running from this USB stick" in the place step: on to where
    /// the archive goes, then the password; nothing is installed or erased.
    pub fn keep_stick(&self) {
        self.system.borrow_mut().take();
        self.kept_stick.set(true);
        self.forget_answers();
        self.stick_cards.set(false);
        self.pw_note.set("");
        // 0.2.89 order: where the archive goes on the stick, then the
        // password.
        self.next_question();
    }

    /// 0.3, running from the stick: a disk card of Live Archive, "Keep
    /// ALP-Archive inside this computer" or Restore was picked (nothing is
    /// erased or opened yet). The password comes next; a restore keeps the
    /// archive as it is, so "encrypt or keep open" is not asked (only an
    /// unencrypted old archive is offered on the stick, disk_cards).
    pub fn stick_picked(&self, p: alp_screen::disk_cards::StickPick) {
        self.system.borrow_mut().take();
        self.kept_stick.set(true);
        self.forget_answers();
        self.stick_cards.set(true);
        self.pw_note.set("");
        if p.reopen {
            // ADR 0041: an encrypted old archive gets an encrypted index on
            // the stick (its key never lies readable there); a plain one
            // the plain index, as before. Never asked on the protect page.
            self.encrypt.set(Some(p.encrypted));
        }
        let pre = p.reopen && p.encrypted;
        let disk = p.disk.disk.clone();
        self.restore.without_lost.set(p.without_lost);
        *self.chosen.borrow_mut() = Some(Pick::Card(p));
        if pre {
            // Demo 0.28 order (owner 2026-12-22): the old password or the
            // 12 words first, checked without changing anything; the
            // password for this computer comes after.
            self.start_pre_restore(&disk);
        } else {
            self.next_question();
        }
    }

    /// The restore page before this computer has a password: both tabs,
    /// the password field, Back to the cards.
    fn start_pre_restore(&self, disk: &str) {
        self.restore.pre.set(true);
        *self.restore.disk.borrow_mut() = disk.to_string();
        self.restore.remembers.set(None);
        self.restore.remember_yes.set_active(true);
        self.restore.wipe();
        self.words_busy.set(false);
        self.words_answered.set(false);
        self.words_note.say(
            "",
            &text(
                &self.texts,
                "restore.note",
                "Nothing on the disks changes until your password or your words are right.",
            ),
        );
        self.restore
            .tab
            .set(alp_screen::restore_view::Tab::Password);
        self.show_restore_form(true);
        self.restore.back.set_visible(true);
        if let Some(w) = self.restore.why.get() {
            w.set_visible(false);
        }
        if let Some(w) = self.stack.child_by_name(PAGES[6]) {
            let (n, of) = self.step_of(PAGES[6]);
            style::set_steps(
                &w,
                n,
                of,
                &step_words(&self.texts, n, of, step_name(PAGES[6])),
            );
        }
        self.stack.set_visible_child_name(PAGES[6]);
        self.restore.pw.grab_focus();
    }

    /// Is the archive's disk picked on the 0.3 stick cards?
    pub fn stick_cards(&self) -> bool {
        self.stick_cards.get()
    }

    /// Was the stick kept on this screen (see [`setup::step_with`])?
    pub fn kept_stick(&self) -> bool {
        self.kept_stick.get()
    }

    /// The lock page's answer; the password is next.
    fn choose_encrypt(&self, yes: bool) {
        self.encrypt.set(Some(yes));
        self.next_question();
    }

    /// What was answered on this screen, for [`setup::password_page`].
    fn answers(&self) -> PwAnswers {
        PwAnswers {
            held: self.held.borrow().is_some(),
            saving: self.sending.get(),
            place: self.asks_place(),
            chosen: self.chosen.borrow().is_some(),
            unnamed: self.asks_name() && !self.named.get(),
            encrypt: self.encrypt.get().is_some(),
        }
    }

    /// The protect page as "please wait" (`on`), or back to its question.
    fn show_saving(&self, on: bool) {
        self.protect_wait.set_visible(on);
        self.protect_spin.set_spinning(on);
        self.lock.root.set_visible(!on);
        // The wait has no question of its own to count.
        if let Some(p) = self.stack.child_by_name(PAGES[7]) {
            style::show_steps(&p, !on && !self.standalone.get());
        }
        self.protect_nav.set_visible(!on);
        if !on {
            return;
        }
        let Some(p) = self.stack.child_by_name(PAGES[7]) else {
            return;
        };
        if let Some(l) = style::find_class(&p, "title-1").and_downcast::<gtk4::Label>() {
            l.set_label(&text(
                &self.texts,
                "setup.saving.title",
                "One moment, please",
            ));
        }
        if let Some(l) = style::find_class(&p, "lead") {
            l.set_visible(false);
        }
    }

    /// Shows a page of the password step, set up for it.
    /// The keyboard walk (keytests.rs) opens the answer pages one by one.
    #[cfg(test)]
    pub fn test_show(&self, page: PwPage) {
        self.show_page(page);
    }

    fn show_page(&self, page: PwPage) {
        match page {
            PwPage::Name => {
                self.show_saving(false);
                self.open(PAGES[13]);
                self.name.grab_focus();
            }
            PwPage::Password => {
                self.show_saving(false);
                self.sync_pw_page();
                self.open(PAGES[0]);
                self.pw1.grab_focus();
            }
            PwPage::Where => {
                let system = self.system.borrow().clone();
                match system {
                    // Setup v3: installing; the install pages ask.
                    Some(sys) => {
                        let hook = self.show_install_photos.borrow().clone();
                        if let Some(f) = hook {
                            f(sys);
                        }
                    }
                    // 0.3 stick cards: the way's cards again.
                    None if self.stick_cards.get() => {
                        let hook = self.back_to_cards.borrow().clone();
                        if let Some(f) = hook {
                            f();
                        }
                    }
                    None if self.place.get() => {
                        let hook = self.show_where_pre.borrow().clone();
                        if let Some(f) = hook {
                            f(self.no_pw.get());
                        }
                    }
                    // Installed (ADR 0032): the photos disks on the
                    // install pages, before the password is sent.
                    None => {
                        let show = self.show_disks.borrow().clone();
                        if let Some(f) = show {
                            f(true);
                        }
                    }
                }
            }
            PwPage::Protect => {
                self.show_saving(false);
                self.sync_protect();
                self.open(PAGES[7]);
                self.protect_go.grab_focus();
            }
            PwPage::Summary => {
                self.fill_summary();
                self.open(PAGES[8]);
                if self.summary_slide.is_visible() {
                    self.summary_slide.grab_focus();
                } else {
                    // Never on Continue: Enter held down (or pressed twice)
                    // on the password page would start the setup, and with
                    // it the deletes.
                    self.summary_back.grab_focus();
                }
            }
            PwPage::Saving => {
                self.show_saving(true);
                self.open(PAGES[7]);
            }
        }
    }

    /// Encryption is chosen and would turn the folder picked into the
    /// whole disk, erased ([`Pick::effective`]).
    fn folder_becomes_erase(&self) -> bool {
        matches!(&*self.chosen.borrow(), Some(Pick::Folder(_, _, Some(_))))
    }

    /// What is made from the answer on the Where page, with the encrypt
    /// answer applied ([`Pick::effective`]).
    fn effective_pick(&self) -> Option<Pick> {
        let enc = self.encrypt.get() == Some(true);
        self.chosen.borrow().as_ref().map(|p| p.effective(enc))
    }

    /// The photos go on a whole disk that is erased and prepared (the only
    /// case encryption is offered, owner 2026-12-12): the whole-disk pick,
    /// disks erased on the install pages, or the disk ALP-OS is installed
    /// on (erased by the install).
    fn whole_disk(&self) -> bool {
        let chosen = self.chosen.borrow().clone();
        match chosen.as_ref() {
            Some(Pick::Erase(..)) => true,
            // A stick card: the disk is erased and prepared; a restore is
            // not (it keeps its own protection).
            Some(Pick::Card(c)) => !c.reopen,
            Some(Pick::Disks(d)) => {
                d.choice.get("reopen").is_none()
                    && (!d.erase.is_empty() || self.system.borrow().is_some())
            }
            // A folder: only where the same disk can be erased instead.
            Some(Pick::Folder(_, _, e)) => e.is_some(),
            Some(Pick::Later) => false,
            // No place question here: only with the install on this disk.
            None => self.system.borrow().is_some(),
        }
    }

    /// The "Ready to set up" lines from the answers on this screen.
    fn fill_summary(&self) {
        let t = &self.texts;
        while let Some(c) = self.summary_rows.first_child() {
            self.summary_rows.remove(&c);
        }
        let hook = self.summary_change.borrow().clone();
        let add = |to: Change, l: Line| {
            let row = summary::line(t, &l);
            if l.change
                && let Some(f) = hook.clone()
            {
                row.connect_clicked(move |_| f(to));
            }
            self.summary_rows.append(&row);
        };
        let early = self.open_early.borrow().is_some();
        let net = self.net_words.borrow().clone();
        add(
            Change::Network,
            Line {
                icon: "alp:cable",
                tone: Tone::Ok,
                title: t.t("summary.net"),
                ready: !net.is_empty(),
                value: if net.is_empty() {
                    t.t("summary.net.none")
                } else {
                    net
                },
                tag: None,
                change: early,
            },
        );
        add(
            Change::Zone,
            Line {
                icon: "alp:globe",
                tone: Tone::Blue,
                title: t.t("summary.zone"),
                value: format!(
                    "{} · {}",
                    crate::welcome::zone_label(),
                    t.t("welcome.language.english")
                ),
                tag: None,
                ready: true,
                change: early,
            },
        );
        let system = self.system.borrow().clone();
        let chosen = self.effective_pick();
        let stick = system.is_none() && self.kept_stick.get();
        add(
            Change::Way,
            Line {
                icon: "alp:pc",
                tone: Tone::Blue,
                title: t.t("summary.system"),
                value: match (&system, stick) {
                    (Some(_), _) => t.t("summary.way.full"),
                    (None, true) => t.t("summary.way.stick"),
                    (None, false) => t.t("summary.system.here"),
                },
                tag: None,
                ready: true,
                change: early && (system.is_some() || stick),
            },
        );
        if system.is_some() || stick {
            add(
                Change::System,
                Line {
                    icon: "alp:disk",
                    tone: Tone::Orange,
                    title: t.t("summary.osdisk"),
                    value: match (&system, &chosen) {
                        (Some(_), Some(Pick::Disks(d))) if !d.system_name.is_empty() => {
                            d.system_name.clone()
                        }
                        (Some(d), _) => d.clone(),
                        (None, _) => t.t("summary.system.stick"),
                    },
                    tag: match (&system, &chosen) {
                        (Some(s), Some(Pick::Disks(d)))
                            if d.choice["delete_os"].as_str() == Some(s) =>
                        {
                            Some((t.t("summary.os.deleted"), Tone::Bad))
                        }
                        (Some(_), Some(Pick::Disks(d))) if d.system_files => {
                            Some((t.t("summary.deleted"), Tone::Warn))
                        }
                        _ => None,
                    },
                    ready: true,
                    change: system.is_some(),
                },
            );
        }
        let will = || (t.t("summary.deleted"), Tone::Warn);
        let blank = || (t.t("summary.prepared"), Tone::Ok);
        let kept = || (t.t("summary.kept"), Tone::Ok);
        let restored = || {
            if self.without_lost() {
                (t.t("summary.without"), Tone::Warn)
            } else {
                (t.t("summary.restored"), Tone::Ok)
            }
        };
        let archive = match &chosen {
            Some(Pick::Folder(_, label, _)) => Some((label.clone(), Some(kept()))),
            Some(Pick::Erase(e, label)) => Some((
                label.clone(),
                Some(if e.iter().any(|e| e.holds_files()) {
                    will()
                } else {
                    blank()
                }),
            )),
            Some(Pick::Later) => Some((t.t("summary.later"), None)),
            Some(Pick::Disks(d)) if d.choice.get("reopen").is_some() => Some((
                if d.data_names.is_empty() {
                    t.t("summary.reopen")
                } else {
                    d.data_names.join(", ")
                },
                Some(restored()),
            )),
            Some(Pick::Disks(d)) if d.data_names.is_empty() => Some((t.t("summary.same"), None)),
            Some(Pick::Disks(d)) => Some((
                d.data_names.join(", "),
                Some(if d.data_files { will() } else { blank() }),
            )),
            // A stick card: any delete was confirmed in the wizard; here
            // it is only named (owner 2026-12-15: nothing after Ready).
            Some(Pick::Card(c)) if c.reopen => Some((c.titles(), Some(restored()))),
            Some(Pick::Card(c)) => Some((
                c.titles(),
                Some(if c.disk.holds_files() || c.delete_os || c.destroy {
                    will()
                } else {
                    blank()
                }),
            )),
            None => None,
        };
        if let Some((value, tag)) = archive {
            add(
                Change::Archive,
                Line {
                    icon: "alp:pics",
                    tone: Tone::Blue,
                    title: t.t("summary.photos"),
                    value,
                    tag,
                    ready: true,
                    change: self.asks_place(),
                },
            );
        }
        let enc = self.encrypt.get() == Some(true);
        let restore = self.restore_card();
        add(
            Change::Lock,
            Line {
                icon: if enc { "alp:lockC" } else { "alp:lockO" },
                tone: if enc { Tone::Blue } else { Tone::Lime },
                title: t.t("summary.protection"),
                value: t.t(if enc {
                    "summary.encrypted"
                } else {
                    "summary.open"
                }),
                // The words come once the archive exists.
                tag: (enc && !restore).then(|| (t.t("summary.words"), Tone::Warn)),
                ready: !enc || restore,
                change: !restore,
            },
        );
        if let Some(n) = self.new_name().as_str() {
            add(
                Change::Name,
                Line {
                    icon: "alp:person",
                    tone: Tone::Violet,
                    title: t.t("name3.label"),
                    value: n.to_string(),
                    tag: None,
                    ready: true,
                    change: true,
                },
            );
        }
        add(
            Change::Password,
            Line {
                icon: "alp:pwd",
                tone: Tone::Warn,
                title: t.t("summary.password"),
                value: t.t(if self.no_pw.get() {
                    "summary.password.none"
                } else {
                    "summary.password.set"
                }),
                tag: None,
                ready: true,
                change: !self.restore.pre.get(),
            },
        );
        // Disks with files on them: the strong warning and the slide here,
        // the only confirm (UX strategy 0.2.89), with a large Cancel.
        // Whatever was chosen before, a disk that is erased is explained
        // (what formatting means) and confirmed with the slide, also when
        // it looks blank (owner, 0.2.92 test).
        let strong = match self.effective_pick() {
            // Confirmed disk by disk on the cards: named here only.
            Some(Pick::Disks(d)) => d.holds_files && !d.erase.is_empty() && !d.agreed,
            Some(Pick::Erase(..)) => true,
            _ => false,
        };
        let holds = match self.effective_pick() {
            Some(Pick::Erase(e, _)) => e.iter().any(|e| e.holds_files()),
            Some(Pick::Disks(d)) => d.holds_files,
            _ => false,
        };
        // The second copy: two disks are formatted (owner, 0.2.93).
        let two = matches!(self.effective_pick(), Some(Pick::Erase(e, _)) if e.len() > 1);
        self.summary_warn.say(
            "bad",
            &if strong && matches!(self.effective_pick(), Some(Pick::Erase(..))) {
                // The words that explain formatting, in one place.
                let first = match (two, holds) {
                    (false, true) => text(
                        t,
                        "summary.format.files",
                        "Formatting prepares the disk for ALPArchive and deletes everything on it: all files, photos and folders, for good. This disk holds files.",
                    ),
                    (false, false) => text(
                        t,
                        "summary.format.blank",
                        "Formatting prepares the disk for ALPArchive and deletes everything on it. This disk looks empty.",
                    ),
                    (true, true) => text(
                        t,
                        "summary.format.files2",
                        "Formatting prepares both disks for ALPArchive and deletes everything on them: all files, photos and folders, for good. At least one of them holds files.",
                    ),
                    (true, false) => text(
                        t,
                        "summary.format.blank2",
                        "Formatting prepares both disks for ALPArchive and deletes everything on them. Both disks look empty.",
                    ),
                };
                let confirm = if two {
                    text(
                        t,
                        "summary.format.confirm2",
                        "Slide to confirm that you want both disks formatted. Nothing is erased before that.",
                    )
                } else {
                    text(
                        t,
                        "summary.format.confirm",
                        "Slide to confirm that you want this disk formatted. Nothing is erased before that.",
                    )
                };
                format!("{first} {confirm}")
            } else if strong {
                text(
                    t,
                    "summary.files",
                    "These disks hold files. Everything on them is erased for good.",
                )
            } else {
                String::new()
            },
        );
        self.summary_slide.set_value(0.0);
        self.summary_slide.set_visible(strong);
        self.summary_slide_hint.set_visible(strong);
        self.summary_go.set_sensitive(!strong);
        style::cancel_role(&self.summary_back, strong, t);
        // What is still missing, next to the button in the fixed bottom bar:
        // on a small screen the slide can be below the fold.
        self.summary_why.set_label(&if strong {
            text(t, "summary.slide", "Slide to the end to erase these disks.")
        } else {
            t.t("summary.why")
        });
        self.summary_why.set_visible(true);
        // With the slide on this page the button says what it does.
        style::set_button_icon_text(
            &self.summary_go,
            "go-next-symbolic",
            &t.t(if strong {
                "summary.go.erase"
            } else {
                "common.continue"
            }),
        );
        // One new disk: said once, quietly, where it can still be changed.
        let one = match &chosen {
            Some(Pick::Erase(e, _)) => e.len() == 1,
            Some(Pick::Disks(d)) => d.choice.get("reopen").is_none() && d.data_names.len() == 1,
            Some(Pick::Card(c)) => !c.reopen && c.second.is_none(),
            _ => false,
        };
        if one {
            let line = style::text(&t.t("summary.one_disk"), &["dim-label"], true);
            line.set_margin_top(style::px(6));
            self.summary_rows.append(&line);
        }
    }

    /// Change on the summary: that question again, then back here with
    /// every other answer kept.
    fn change(&self, c: Change) {
        if self.sending.get() {
            return;
        }
        let early = self.open_early.borrow().clone();
        match c {
            Change::Network | Change::Zone => {
                if let Some(f) = early {
                    f(if c == Change::Network {
                        Jump::Network
                    } else {
                        Jump::Zone
                    });
                }
            }
            // Another way asks everything after it again.
            Change::Way => {
                if let Some(f) = early {
                    self.forget_answers();
                    self.kept_stick.set(false);
                    f(Jump::Place);
                }
            }
            Change::System => self.back_before_place(),
            Change::Archive => {
                self.chosen.borrow_mut().take();
                if !self.restore_card() {
                    self.encrypt.set(None);
                }
                self.next_question();
            }
            Change::Lock => {
                let was = self.encrypt.replace(None);
                self.next_question();
                if was == Some(true) && self.lock.encrypt.is_sensitive() {
                    self.lock.encrypt.set_active(true);
                }
            }
            Change::Name => {
                self.named.set(false);
                self.next_question();
            }
            Change::Password => {
                self.held.borrow_mut().take();
                self.no_pw.set(false);
                self.pw_note.set("");
                self.show_page(PwPage::Password);
            }
        }
    }

    /// The Where page's answer to the disk picked before the password
    /// (made, or "Later" sent), see `where_page::WhereUi::on_applied`.
    /// Done: the wait lasts until alpd's state moves on (the archive being
    /// made, or the next step). Failed: the Where page shows why.
    pub fn pick_applied(&self, ok: bool) {
        if !ok {
            // A restore checked before the password ends here: its secret
            // never opens another disk (review of 75d3f3c, item 1).
            if self.restore.pre.replace(false) {
                self.restore.auto.set(false);
                self.restore.kept_old.set(false);
                self.words_busy.set(false);
                self.wipe_typed();
            }
            self.sending.set(false);
            self.show_saving(false);
            let _ = self.tx.send(Msg::Refresh);
        }
    }

    /// Where the password save is, for [`setup::holds_signed_out`]: only
    /// while this screen waits for the setup to move on (`sending`).
    pub fn pw_save(&self) -> setup::PwSave {
        if !self.sending.get() {
            return setup::PwSave::Idle;
        }
        match (self.pw_out.get(), self.pw_answered.get()) {
            (Some(t), _) => setup::PwSave::Out(t.elapsed()),
            (None, Some(t)) => setup::PwSave::Answered(t.elapsed()),
            (None, None) => setup::PwSave::Idle,
        }
    }

    /// The disk picked is being erased and prepared (install.rs
    /// `erase_picked`): stop waiting; the install progress, then the pool
    /// page, follow.
    pub fn erase_started(&self) {
        self.sending.set(false);
        self.show_saving(false);
    }

    /// A disk of the old archive is lost, and it is opened without it.
    fn without_lost(&self) -> bool {
        self.restore.without_lost.get()
    }

    fn start_pool(&self) {
        self.pool_asked.set(true);
        let body = json!({"without_lost": self.without_lost()});
        self.call(move |c| SetupMsg::PoolStarted(c.post("live/archive/create-pool", &body)));
    }

    /// Restore page (ADR 0041): opens the old archive with the tab's
    /// secret. Words: lower case, one space between, with the passphrase
    /// and, while the screen still holds it, this system's ALP-OS Password
    /// (the disks' password slots then move to it). Password: the one this
    /// system was just set up with (held, or typed again after a restart).
    /// The words stay on the screen until the archive is open, so a typo
    /// can be fixed without typing them all again.
    fn reopen(&self) {
        use alp_screen::restore_view::{self, Tab};
        if self.words_busy.get() {
            return;
        }
        for e in &self.words {
            e.remove_css_class("error");
        }
        self.restore.no_offer();
        let without_lost = self.without_lost();
        let tab = self.restore.tab.get();
        let held = self.setup_pw.borrow().clone();
        let mut words = Zeroizing::new(String::new());
        let mut pp = Zeroizing::new(String::new());
        let password = match tab {
            Tab::Password => {
                let p = held.unwrap_or_else(|| Zeroizing::new(self.restore.pw.text().to_string()));
                if p.is_empty() {
                    self.words_note.say(
                        "bad",
                        &text(
                            &self.texts,
                            "restore.pw.missing",
                            "Please type your ALP-OS Password.",
                        ),
                    );
                    self.restore.pw.grab_focus();
                    return;
                }
                Some(p)
            }
            Tab::Words => {
                let typed: Vec<Zeroizing<String>> = self
                    .words
                    .iter()
                    .filter(|e| WidgetExt::is_visible(*e))
                    .map(|e| Zeroizing::new(e.text().trim().to_lowercase()))
                    .collect();
                if let Some(i) = typed.iter().position(|w| w.is_empty()) {
                    self.words_note.say(
                        "bad",
                        &text(
                            &self.texts,
                            "reopen.missing",
                            "Please type all the words. Word {n} is empty.",
                        )
                        .replace("{n}", &(i + 1).to_string()),
                    );
                    self.words[i].add_css_class("error");
                    self.words[i].grab_focus();
                    return;
                }
                words = Zeroizing::new(
                    typed
                        .iter()
                        .map(|w| w.as_str())
                        .collect::<Vec<_>>()
                        .join(" "),
                );
                if self.pp_on.is_active() {
                    pp = Zeroizing::new(self.pp.text().to_string());
                }
                held
            }
        };
        if self.restore.pre.get() {
            self.test_old(tab, words, pp, password);
            return;
        }
        self.restore.wipe();
        self.restore
            .sent
            .set((tab, tab == Tab::Words && password.is_some()));
        self.words_busy.set(true);
        self.words_answered.set(false);
        self.words_go.set_sensitive(false);
        self.words_form.set_sensitive(false);
        self.restore.pw_box.set_sensitive(false);
        self.words_note.say(
            "",
            &match tab {
                Tab::Password => text(
                    &self.texts,
                    "restore.checking.pw",
                    "Checking your password…",
                ),
                Tab::Words => text(
                    &self.texts,
                    "reopen.checking",
                    "Checking your recovery words…",
                ),
            },
        );
        self.call(move |c| {
            let mut body =
                restore_view::body(tab, &words, &pp, password.as_deref().map(|p| p.as_str()));
            body["without_lost"] = without_lost.into();
            let r = c.post_slow("live/archive/reopen-pool", &body);
            // The body held the secrets: overwrite them before it is dropped.
            for k in ["words", "passphrase", "password"] {
                if let Some(Value::String(s)) = body.get_mut(k) {
                    zeroize::Zeroize::zeroize(s);
                }
            }
            SetupMsg::Reopen(r)
        });
    }

    /// Before this computer has a password: is the secret right? A
    /// read-only check of the old archive's disks (`archive/test-old`);
    /// the three steps show meanwhile. The words stay on the screen for
    /// the real opening; a typed password comes back with the answer.
    fn test_old(
        &self,
        tab: alp_screen::restore_view::Tab,
        words: Zeroizing<String>,
        pp: Zeroizing<String>,
        password: Option<Zeroizing<String>>,
    ) {
        use alp_screen::restore_view;
        self.restore.pw.set_text("");
        self.words_busy.set(true);
        self.words_answered.set(false);
        self.words_note.set("");
        self.show_restore_form(false);
        self.restore.back.set_visible(false);
        self.restore.show_step(0);
        let disk = self.restore.disk.borrow().clone();
        self.call(move |c| {
            let pw = password.unwrap_or_default();
            let mut body = restore_view::test_body(&disk, tab, &words, &pp, &pw);
            let r = c.post_slow("live/archive/test-old", &body);
            for k in ["words", "passphrase", "password"] {
                if let Some(Value::String(s)) = body.get_mut(k) {
                    zeroize::Zeroize::zeroize(s);
                }
            }
            SetupMsg::TestOld(r, tab, pw)
        });
    }

    /// Every disk of the old archive that the secret opened is kept with
    /// the pick; `false` when one is missing (or the disks changed).
    fn all_old_disks(&self, answer: &Value) -> bool {
        let old = alp_screen::restore_view::old_disks(answer);
        let mut chosen = self.chosen.borrow_mut();
        let Some(Pick::Card(c)) = chosen.as_ref() else {
            return true;
        };
        // An answer without disks: this disk alone, as before.
        if old.missing > 0 && !self.restore.without_lost.get() {
            return false;
        }
        if old.disks.is_empty() {
            return true;
        }
        let Some(with) = c.clone().with_old(&old.disks) else {
            return false;
        };
        *chosen = Some(Pick::Card(with));
        true
    }

    /// `archive/test-old` answered for the restore page.
    fn tested_old(
        &self,
        r: Result<Value, ApiError>,
        tab: alp_screen::restore_view::Tab,
        pw: Zeroizing<String>,
    ) {
        use alp_screen::restore_view::{Tab, opens};
        self.words_busy.set(false);
        if !self.restore.pre.get() {
            return;
        }
        let t = &self.texts;
        let wrong = |key: &str, fallback: &str, to: Tab| {
            self.restore.tab.set(to);
            self.show_restore_form(true);
            self.restore.back.set_visible(true);
            self.words_answered.set(true);
            self.words_note.say("bad", &text(t, key, fallback));
            self.stack.set_visible_child_name(PAGES[6]);
        };
        match r {
            Ok(v) if opens(&v) && !self.all_old_disks(&v) => {
                wrong(
                    "restore.missing",
                    "This archive is on more than one disk, and not all of them could be opened. Connect every disk of the archive and try again, or use the 12 recovery words. Is a disk lost for good? Without it you can look at your files and copy them to another disk, but nothing new is saved.",
                    tab,
                );
                if alp_screen::restore_view::old_disks(&v).missing > 0 {
                    *self.restore.without_held.borrow_mut() = Some((v, tab, pw));
                    self.restore.without_go[0].set_visible(true);
                }
            }
            Ok(v) if opens(&v) => match tab {
                // The old password opens it: it becomes this computer's
                // password too; on to opening the archive.
                Tab::Password => {
                    self.restore.kept_old.set(true);
                    self.send_restore_password(pw);
                }
                // The words open it: "Do you remember your ALP-OS
                // Password?" at once.
                Tab::Words => self.show_rpw(),
            },
            Ok(_) => match tab {
                Tab::Password => wrong(
                    "restore.pw.wrong.pre",
                    "That is not your ALP-OS Password. Try again, or use your 12 recovery words.",
                    Tab::Password,
                ),
                Tab::Words => wrong(
                    "reopen.wrong",
                    "These words do not open this archive. Nothing was changed. Please check each word and try again.",
                    Tab::Words,
                ),
            },
            Err(e) if e.key == "restore.no_password_slot" => wrong(
                "restore.pw.none",
                "This archive was made with an older version: it opens only with its 12 recovery words.",
                Tab::Words,
            ),
            Err(e) => {
                self.restore.tab.set(tab);
                self.show_restore_form(true);
                self.restore.back.set_visible(true);
                self.words_answered.set(true);
                self.words_note.say("bad", &error_text(t, &e));
                self.stack.set_visible_child_name(PAGES[6]);
            }
        }
    }

    /// The rpw page: Yes (the old password) or No (a new one, a must).
    fn show_rpw(&self) {
        self.restore.wipe_rpw();
        self.restore.rpw_note.set("");
        self.restore.remembers.set(Some(true));
        self.restore.remember_yes.set_active(true);
        self.sync_rpw();
        if let Some(w) = self.stack.child_by_name(PAGES[11]) {
            let (n, of) = self.step_of(PAGES[11]);
            style::set_steps(
                &w,
                n,
                of,
                &step_words(&self.texts, n, of, step_name(PAGES[11])),
            );
        }
        self.stack.set_visible_child_name(PAGES[11]);
        self.restore.rpw_old.grab_focus();
    }

    /// The rpw page for the answer: the old password's field, or the new
    /// one twice (Continue only once both ticks are met).
    fn sync_rpw(&self) {
        let new = self.restore.remembers.get() == Some(false);
        self.restore.rpw_old_box.set_visible(!new);
        self.restore.rpw_new_box.set_visible(new);
        self.restore.rpw_note.set("");
        self.restore.wipe_rpw();
        // Not before there is a password to try (demo).
        self.restore.rpw_go.set_sensitive(false);
        if self.stack.visible_child_name().as_deref() == Some(PAGES[11]) {
            if new {
                self.restore.rpw_new1.grab_focus();
            } else {
                self.restore.rpw_old.grab_focus();
            }
        }
    }

    /// Continue on the rpw page.
    fn rpw_continue(&self) {
        if self.words_busy.get() || !self.restore.pre.get() {
            return;
        }
        let t = &self.texts;
        if self.restore.remembers.get() == Some(false) {
            let a = Zeroizing::new(self.restore.rpw_new1.text().to_string());
            let b = Zeroizing::new(self.restore.rpw_new2.text().to_string());
            if !alp_screen::password_rules::check(&a, &b).ok() {
                self.restore.rpw_note.say(
                    "bad",
                    &text(
                        t,
                        "rpw.new.bad",
                        "Use at least 8 characters, and type the same password twice.",
                    ),
                );
                return;
            }
            self.restore.wipe_rpw();
            self.restore.kept_old.set(false);
            self.send_restore_password(a);
            return;
        }
        let old = Zeroizing::new(self.restore.rpw_old.text().to_string());
        if old.is_empty() {
            self.restore.rpw_note.say(
                "bad",
                &text(t, "restore.pw.missing", "Please type your ALP-OS Password."),
            );
            self.restore.rpw_old.grab_focus();
            return;
        }
        self.restore.wipe_rpw();
        self.words_busy.set(true);
        self.restore.rpw_go.set_sensitive(false);
        self.restore.rpw_note.say(
            "",
            &text(t, "restore.checking.pw", "Checking your password…"),
        );
        let disk = self.restore.disk.borrow().clone();
        self.call(move |c| {
            use alp_screen::restore_view::{Tab, test_body};
            let mut body = test_body(&disk, Tab::Password, "", "", &old);
            let r = c.post_slow("live/archive/test-old", &body);
            if let Some(Value::String(s)) = body.get_mut("password") {
                zeroize::Zeroize::zeroize(s);
            }
            SetupMsg::RpwOld(r, old)
        });
    }

    /// The old password was checked on the rpw page.
    fn rpw_checked(&self, r: Result<Value, ApiError>, pw: Zeroizing<String>) {
        self.words_busy.set(false);
        self.restore
            .rpw_go
            .set_sensitive(!self.restore.rpw_old.text().is_empty());
        if !self.restore.pre.get() {
            return;
        }
        let t = &self.texts;
        match r {
            Ok(v) if alp_screen::restore_view::opens(&v) => {
                self.restore.kept_old.set(true);
                self.send_restore_password(pw);
            }
            Ok(_) => {
                self.restore.rpw_note.say(
                    "bad",
                    &text(
                        t,
                        "rpw.old.wrong",
                        "That is not your ALP-OS Password. Try again, or choose to set a new one.",
                    ),
                );
                self.restore.rpw_old.grab_focus();
            }
            // Made before 0.3: no old password on the disks to check, so a
            // new one is chosen.
            Err(e) if e.key == "restore.no_password_slot" => {
                self.restore.remember_no.set_active(true);
                self.restore.rpw_note.say(
                    "warn",
                    &text(
                        t,
                        "rpw.old.none",
                        "This archive was made with an older version and keeps no password. Please choose a new one.",
                    ),
                );
            }
            Err(e) => self.restore.rpw_note.say("bad", &error_text(t, &e)),
        }
    }

    /// The restore's password could not be saved: its page again (the
    /// restore page for the old password, else the rpw page) with `why`.
    fn restore_pw_failed(&self, why: &str) {
        self.restore.auto.set(false);
        self.restore.lost.set(false);
        self.sending.set(false);
        self.setup_pw.borrow_mut().take();
        if self.restore.tab.get() == alp_screen::restore_view::Tab::Password {
            self.show_restore_form(true);
            self.restore.back.set_visible(true);
            self.words_note.say("bad", why);
            self.stack.set_visible_child_name(PAGES[6]);
        } else {
            self.show_rpw();
            self.restore.rpw_note.say("bad", why);
        }
    }

    /// The secret was right and the password for this computer is known:
    /// set this computer up with it (an encrypted index); once alpd asks
    /// for the old archive, it is opened at once (`show`, Step::Words).
    fn send_restore_password(&self, pw: Zeroizing<String>) {
        self.restore.auto.set(true);
        self.words_answered.set(false);
        *self.held.borrow_mut() = Some(pw);
        self.send_password();
        self.show_restore_form(false);
        self.restore.back.set_visible(false);
        self.restore.show_step(0);
        self.stack.set_visible_child_name(PAGES[6]);
    }

    /// The restore page shows `tab` (the password field only when the
    /// screen no longer holds the password set a moment ago).
    fn restore_tab(&self, tab: alp_screen::restore_view::Tab) {
        use alp_screen::restore_view::Tab;
        self.restore.tab.set(tab);
        self.restore.sync_tabs();
        let tab = self.restore.tab.get();
        let held = self.setup_pw.borrow().is_some();
        self.restore.pw_box.set_visible(tab == Tab::Password);
        self.restore.pw_field.set_visible(!held);
        self.restore.pw_line.root.set_visible(held);
        self.words_form.set_visible(tab == Tab::Words);
    }

    /// The restore form (tabs, fields, Restore), or the three steps while
    /// the archive opens.
    fn show_restore_form(&self, on: bool) {
        self.restore.steps.set_visible(!on);
        self.words_go.set_visible(on);
        if let Some(f) = self.restore.foot.get() {
            f.set_visible(on);
        }
        if let Some(p) = self.stack.child_by_name(PAGES[6]) {
            let t = &self.texts;
            let (title, lead) = if on {
                (
                    text(t, "restore.title", "Restore your ALP-Archive"),
                    text(
                        t,
                        "restore.sub",
                        "Open it with your ALP-OS Password or your 12 recovery words.",
                    ),
                )
            } else {
                (
                    text(t, "restoring.title", "Restoring your ALP-Archive"),
                    text(
                        t,
                        "restoring.sub",
                        "Please leave the computer on and the disks plugged in.",
                    ),
                )
            };
            if let Some(l) = style::find_class(&p, "title-1").and_downcast::<gtk4::Label>() {
                l.set_label(&title);
            }
            if let Some(l) = style::find_class(&p, "lead").and_downcast::<gtk4::Label>() {
                l.set_label(&lead);
            }
        }
        if on {
            self.restore_tab(self.restore.tab.get());
            let busy = self.words_busy.get();
            self.words_form.set_sensitive(!busy);
            self.restore.pw_box.set_sensitive(!busy);
        } else {
            self.restore.tabs.set_visible(false);
            self.restore.pw_box.set_visible(false);
            self.words_form.set_visible(false);
        }
    }

    /// An old archive was picked on the stick's cards (an encrypted one
    /// never reaches the summary: its restore page comes first).
    fn restore_card(&self) -> bool {
        matches!(&*self.chosen.borrow(), Some(Pick::Card(c)) if c.reopen)
    }

    /// A disk of the old archive is not connected.
    fn one_missing(&self) -> String {
        text(
            &self.texts,
            "restore.missing.one",
            "This archive is on more than one disk, and one of them is not connected. Connect it, then click Try again. Is it lost for good? Without it you can look at your files and copy them to another disk, but nothing new is saved.",
        )
    }

    /// The restored page's password line, and its Continue ready.
    fn show_restored(&self) {
        use alp_screen::restore_view::password_line;
        let (by, _) = self.restore.sent.get();
        let (key, fallback) = password_line(by, self.restore.kept_old.get(), self.without_lost());
        if let Some(l) = style::find_class(self.restore.done_pw.upcast_ref(), "row-line")
            .and_downcast::<gtk4::Label>()
        {
            l.set_label(&text(&self.texts, key, fallback));
        }
        if self.without_lost() {
            self.say_look_only(PAGES[9]);
            self.restored_phones.set_visible(false);
        }
        let stick = self.kept_stick.get() || self.place.get();
        self.restored_where.set_visible(stick);
        // Going on is keeping the stick (demo 0.28).
        style::set_button_text(
            &self.restore.done_go,
            &self.texts.t(if stick {
                "restored.keep"
            } else {
                "common.continue"
            }),
        );
        if self.stack.visible_child_name().as_deref() != Some(PAGES[9]) {
            self.restore.done_go.set_sensitive(true);
        }
    }

    /// The restored page is due: the archive was opened in this setup and
    /// Continue was not pressed yet.
    fn restored_due(&self, step: &Step) -> bool {
        self.restore.ran.get() && !self.restore.acked.get() && !matches!(step, Step::Words { .. })
    }

    /// Forget the typed recovery words and passphrase.
    fn wipe_typed(&self) {
        for e in &self.words {
            e.set_text("");
            e.remove_css_class("error");
        }
        self.restore.wipe();
        self.pp.set_text("");
    }

    /// Does the recovery step ask for the password? Not when it was set
    /// on this screen in this setup (UX review 0.2.86, P1 setup 8): it is
    /// still in memory then, never written anywhere.
    fn asks_password(&self) -> bool {
        // Setup v3: alpd holds the installed archive's words already.
        if self.install_words.get() && !self.standalone.get() {
            return false;
        }
        self.standalone.get() || self.setup_pw.borrow().is_none()
    }

    /// "Making your recovery code...", and after 10 s why it can take longer.
    fn say_making(&self) {
        let making = self.texts.t("recovery.making");
        self.rec_note.wait(&making);
        let (line, slow) = (
            self.rec_note.label.clone(),
            self.texts.t("recovery.making.slow"),
        );
        gtk4::glib::timeout_add_seconds_local_once(10, move || {
            if line.label() == making {
                line.set_label(&slow);
            }
        });
    }

    fn make_recovery(&self) {
        if self.install_words.get() && !self.standalone.get() {
            self.rec_make.set_sensitive(false);
            self.say_making();
            self.call(|c| SetupMsg::RecoveryMade(c.post("live/install/words", &json!({}))));
            return;
        }
        let kept = if self.asks_password() {
            None
        } else {
            self.setup_pw.borrow().clone()
        };
        let pw = kept.unwrap_or_else(|| Zeroizing::new(self.rec_pw.text().to_string()));
        if pw.is_empty() {
            self.rec_note.say("bad", &self.texts.t("pw.label"));
            self.rec_pw.grab_focus();
            return;
        }
        self.rec_pw.set_text("");
        self.rec_make.set_sensitive(false);
        self.say_making();
        self.call(move |c| {
            SetupMsg::RecoveryMade(
                c.post_slow("live/recovery/create", &json!({"password": pw.as_str()})),
            )
        });
    }

    /// Opens one of this module's pages with its step line.
    fn open(&self, page: &str) {
        if let Some(w) = self.stack.child_by_name(page) {
            let (n, of) = self.step_of(page);
            style::set_steps(&w, n, of, &step_words(&self.texts, n, of, step_name(page)));
            style::scroll_top(&w);
        }
        self.stack.set_visible_child_name(page);
    }

    /// The lead of `page` says what an archive without its lost disk is for.
    fn say_look_only(&self, page: &str) {
        let lead = self
            .stack
            .child_by_name(page)
            .and_then(|p| style::find_class(&p, "lead").and_downcast::<gtk4::Label>());
        if let Some(l) = lead {
            l.set_label(&self.texts.t("restored.without"));
        }
    }

    /// WELCOME HOME!, the last page of the setup.
    fn welcome_home(&self) {
        if self.without_lost() {
            self.say_look_only(PAGES[12]);
            self.home_more.set_visible(false);
            self.home_gallery.set_visible(false);
        }
        self.home_go.set_sensitive(true);
        self.home_note.set("");
        self.open(PAGES[12]);
        self.home_go.grab_focus();
    }

    fn ask_words(&self) {
        // The page names the words it asks for.
        let n = self.asked.get().map(|n| n.to_string());
        if let Some(l) = self
            .stack
            .child_by_name(PAGES[3])
            .and_then(|p| style::find_class(&p, "lead"))
            .and_downcast::<gtk4::Label>()
        {
            l.set_label(
                &self
                    .texts
                    .fill("check.sub", &[("a", &n[0]), ("b", &n[1]), ("c", &n[2])]),
            );
        }
        for (i, n) in self.asked.get().iter().enumerate() {
            self.confirm_labels[i].set_label(
                &self
                    .texts
                    .fill("recovery.confirm.n", &[("n", &n.to_string())]),
            );
            self.confirm_entries[i].set_text("");
        }
        self.confirm_note.set("");
        self.open(PAGES[3]);
        self.confirm_entries[0].grab_focus();
    }

    fn commit_words(&self) {
        let mut words = serde_json::Map::new();
        for (i, n) in self.asked.get().iter().enumerate() {
            words.insert(
                n.to_string(),
                Value::String(self.confirm_entries[i].text().trim().to_lowercase()),
            );
        }
        self.confirm_go.set_sensitive(false);
        self.confirm_note.wait(&self.texts.t("recovery.confirming"));
        let body = json!({ "words": words });
        let path = if self.install_words.get() && !self.standalone.get() {
            "live/install/words/commit"
        } else {
            "live/recovery/commit"
        };
        self.call(move |c| SetupMsg::Committed(c.post_slow(path, &body)));
    }

    /// Settings > Password: the recovery pages, outside first-start setup.
    /// `answer` is a code just made by Replace (its words show at once).
    pub fn open_recovery(&self, answer: Option<Value>) {
        if !self.open.get() {
            return;
        }
        self.standalone.set(true);
        self.rec_later_box.set_visible(true);
        self.rec_why.set_visible(false);
        self.wipe_words();
        self.rec_note.set("");
        self.stack.set_visible_child_name(PAGES[2]);
        match answer {
            Some(v) => self.handle(SetupMsg::RecoveryMade(Ok(v))),
            None => {
                self.rec_pw.grab_focus();
            }
        }
    }

    /// Are the recovery pages open from Settings (not first setup)?
    pub fn is_standalone(&self) -> bool {
        self.standalone.get()
    }

    /// The screen locks: the recovery pages opened from Settings close and
    /// their words are wiped (review S2, 2026-11-28).
    pub fn close_standalone(&self) {
        if self.standalone.get() {
            self.leave_standalone(true);
        }
    }

    /// Leaves the recovery pages for Settings; a code not yet saved is
    /// discarded (the old one keeps working).
    fn leave_standalone(&self, discard: bool) {
        self.standalone.set(false);
        self.rec_later_box.set_visible(false);
        self.rec_why.set_visible(true);
        self.wipe_words();
        if discard {
            self.call(|c| SetupMsg::Saved(c.post("live/recovery/discard", &json!({}))));
        }
        if let Some(f) = self.on_standalone_done.borrow().as_ref() {
            f();
        }
    }

    /// Forget the words shown (also from the screen).
    pub fn wipe_words(&self) {
        for w in &self.rec_words {
            w.set_label("");
        }
        self.rec_paper.set_visible(false);
        self.rec_keep.root.set_visible(false);
        self.rec_what.root.set_visible(true);
        self.rec_ask.set_visible(self.asks_password());
        self.rec_make.set_visible(true);
        self.rec_saved.set_visible(false);
        for e in &self.confirm_entries {
            e.set_text("");
        }
    }

    /// The state's setup step; `None` once setup is over. Returns whether a
    /// setup page is showing (main.rs then leaves the other pages alone).
    pub fn show(&self, step: Option<&Step>) -> bool {
        let visible = self.stack.visible_child_name();
        let on_setup = visible.as_deref().is_some_and(|v| PAGES.contains(&v));
        // The restore's password save got no answer: still asked for, it
        // was not saved (type it again); moved on, it was, so the card is
        // applied as after a saved password.
        if self.restore.lost.get() && self.restore.auto.get() {
            use alp_screen::restore_view::{Lost, lost_answer};
            match lost_answer(step) {
                Lost::Retype => {
                    let why = self.texts.err("api.unreachable", "");
                    self.restore_pw_failed(&why);
                    return true;
                }
                // Signed out: the sign-in page (main.rs); the pick stays.
                Lost::Wait => return false,
                Lost::Apply => {
                    self.restore.lost.set(false);
                    self.pw_answered.set(Some(std::time::Instant::now()));
                    let enc = self.encrypt.get() == Some(true);
                    let pick = self.chosen.borrow_mut().take().map(|p| p.effective(enc));
                    if let Some(f) = self.after_password.borrow().as_ref() {
                        f(pick);
                    }
                }
            }
        }
        // Before this computer has a password the restore page keeps the
        // words typed there, for the real opening.
        if !matches!(step, Some(Step::Words { .. })) && !self.restore.pre.get() {
            self.wipe_typed();
        }
        // The held password only lives while the password step lasts.
        // (The encrypt answer stays: it counts the steps after it.) While
        // it is saved, a state read that has not caught up changes nothing
        // (laptop report 0.2.88).
        let holding = self.sending.get() && step.is_some_and(setup::saving_holds);
        if !holding && !matches!(step, Some(Step::Password)) {
            self.held.borrow_mut().take();
            self.chosen.borrow_mut().take();
            if self.sending.replace(false) {
                self.show_saving(false);
            }
        }
        if self.standalone.get() {
            if on_setup {
                return true;
            }
            self.standalone.set(false);
            self.rec_later_box.set_visible(false);
            self.rec_why.set_visible(true);
        }
        if !matches!(
            step,
            Some(
                Step::Password
                    | Step::Where { .. }
                    | Step::Disks
                    | Step::Pool { .. }
                    | Step::Recovery
                    | Step::Preparing(_)
                    // ADR 0041: the restore page opens the archive with it,
                    // or gives it to the disks after the words.
                    | Step::Words { .. }
            )
        ) {
            self.setup_pw.borrow_mut().take();
        }
        // The restore page before this computer has a password (checking
        // the secret, the rpw page, then setting the password up): it
        // stays until alpd asks for the old archive.
        if self.restore.pre.get() && !matches!(step, None | Some(Step::Words { .. })) {
            return true;
        }
        // Restored, and setup has nothing more to ask: the restored page
        // first, until Continue.
        if step.is_none() && self.restore.ran.get() && !self.restore.acked.get() {
            self.show_restored();
            if visible.as_deref() != Some(PAGES[9]) {
                self.stack.set_visible_child_name(PAGES[9]);
            }
            return true;
        }
        let Some(step) = step else {
            if on_setup {
                self.wipe_words();
                self.stack.set_visible_child_name("home");
            }
            return false;
        };
        // Pairing pages opened from the phone step stay until they close.
        if visible.as_deref().is_some_and(|v| v.starts_with("pair-")) {
            return true;
        }
        // Setup v3: the install stopped; its loading page with the reason
        // stays until Back (alpd says Password again meanwhile).
        if self.install_back.get() && matches!(step, Step::Password) {
            return true;
        }
        let want = match step {
            // Where ALP-OS lives: the install pages (install on a disk, or
            // keep running from the stick); they stay while in use.
            Step::Place => {
                let on_install = visible
                    .as_deref()
                    .is_some_and(|v| v == "install" || v.starts_with("install-"));
                let open = self.open_install.borrow().clone();
                if !on_install && let Some(f) = open {
                    f();
                }
                return true;
            }
            // Saved, and the disk answered before it is being applied.
            Step::Where { .. } if holding => {
                self.show_saving(true);
                PAGES[7]
            }
            // A restart after the password was saved, before the place
            // was made: the ways page again (the pick lived only on this
            // screen), once per run.
            Step::Where { locked, .. }
                if setup::ways_after_restart(
                    step,
                    self.pw_out.get().is_some() || self.pw_answered.get().is_some(),
                    self.stick_cards.get(),
                    visible.as_deref().is_some_and(|v| {
                        v == "install" || v.starts_with("install-") || v == crate::where_page::PAGE
                    }),
                ) =>
            {
                let open = self.open_ways.borrow().clone();
                if let Some(f) = open {
                    f(*locked);
                    return true;
                }
                if let Some(f) = self.show_where.borrow().as_ref() {
                    f(step);
                }
                return true;
            }
            // Running from the stick, no archive yet: the Where page (its
            // module); the install pages opened from it stay while in use.
            Step::Where { .. } => {
                if let Some(f) = self.show_where.borrow().as_ref() {
                    f(step);
                }
                if let Some(w) = self.stack.child_by_name(crate::where_page::PAGE) {
                    let (n, of) = self.step_of(crate::where_page::PAGE);
                    let name = step_name(crate::where_page::PAGE);
                    style::set_steps(&w, n, of, &step_words(&self.texts, n, of, name));
                }
                return true;
            }
            Step::Installed => {
                self.install_words.set(false);
                PAGES[5]
            }
            // Setup v3: installing and preparing, still from the stick.
            Step::Preparing(Prep::Words) if visible.as_deref() == Some(PAGES[3]) => PAGES[3],
            Step::Preparing(prep) => {
                let failed = matches!(prep, Prep::Failed(_)) || self.finish_failed.get();
                self.sync_pool_leave(step, failed);
                self.show_prep(prep)
            }
            // Password set, disks not chosen yet (a restart in between, or
            // they could not be prepared): the install pages, which stay
            // while in use (their progress page too).
            Step::Disks => {
                let on_install = visible
                    .as_deref()
                    .is_some_and(|v| v == "install" || v.starts_with("install-"));
                if !on_install && let Some(f) = self.show_disks.borrow().as_ref() {
                    f(false);
                }
                return true;
            }
            // The archive's place (stick: the Where page; installing or
            // installed: the install pages), then the password, then
            // encrypt or keep open; the password is sent last (0.2.89
            // spec 4.1). The page comes from the answers on this screen,
            // never from the state alone ([`setup::password_page`]).
            Step::Password => match setup::password_page(self.answers()) {
                PwPage::Name => PAGES[13],
                PwPage::Password => PAGES[0],
                PwPage::Where => {
                    let installing = self.system.borrow().is_some()
                        || self.choose.get()
                        || self.stick_cards.get();
                    let on_where = visible.as_deref() == Some(crate::where_page::PAGE)
                        || (installing
                            && visible
                                .as_deref()
                                .is_some_and(|v| v == "install" || v.starts_with("install-")));
                    if !on_where {
                        self.show_page(PwPage::Where);
                    }
                    if let Some(w) = self.stack.child_by_name(crate::where_page::PAGE) {
                        let (n, of) = self.step_of(crate::where_page::PAGE);
                        let name = step_name(crate::where_page::PAGE);
                        style::set_steps(&w, n, of, &step_words(&self.texts, n, of, name));
                    }
                    return true;
                }
                PwPage::Protect => PAGES[7],
                PwPage::Summary => {
                    if visible.as_deref() != Some(PAGES[8]) {
                        self.fill_summary();
                    }
                    PAGES[8]
                }
                PwPage::Saving => {
                    self.show_saving(true);
                    PAGES[7]
                }
            },
            Step::Pool {
                start,
                percent,
                failed,
                one_missing,
                ..
            } => {
                self.restore.without_go[2].set_visible(*one_missing);
                self.sync_pool_leave(step, failed.is_some());
                // ALP-OS runs already: only the disk and the archive.
                self.ms.show_row(1, false);
                self.ms.at(failed
                    .is_none()
                    .then_some(if *percent == 0 { 0 } else { 2 }));
                self.ms
                    .percent((*percent > 0 && failed.is_none()).then_some(*percent));
                match failed {
                    Some(_) if *one_missing => {
                        self.pool_line.say("bad", &self.one_missing());
                        self.pool_retry.set_visible(true);
                    }
                    Some(why) => {
                        self.pool_line.say("bad", why);
                        self.pool_retry.set_visible(true);
                    }
                    None => {
                        self.pool_line.set("");
                        self.pool_retry.set_visible(false);
                    }
                }
                if *start && !self.pool_asked.get() {
                    self.start_pool();
                }
                PAGES[1]
            }
            _ if self.restored_due(step) => {
                self.show_restored();
                PAGES[9]
            }
            Step::Words {
                running,
                message,
                failed,
                ..
            } => {
                use alp_screen::restore_view::{Failure, failure, milestone};
                let busy = *running || self.words_busy.get();
                self.words_go.set_sensitive(!busy);
                if *running {
                    self.restore.ran.set(true);
                    self.restore.acked.set(false);
                    self.words_answered.set(false);
                    self.words_note.set("");
                    self.show_restore_form(false);
                    self.restore.show_step(milestone(message));
                    PAGES[6]
                } else if let Some((key, why)) = failed
                    && !self.words_answered.get()
                    && !self.words_busy.get()
                {
                    let f = failure(key, why);
                    // Not restored: no "restored" page after this.
                    self.restore.ran.set(false);
                    if f.stays() {
                        // Once: the person may then pick the other tab
                        // (review S3); a new try shows the next answer.
                        self.words_answered.set(true);
                        self.restore.tab.set(f.tab(self.restore.tab.get()));
                        self.show_restore_form(true);
                        let (k, fallback) = match f {
                            Failure::WrongPassword => (
                                "restore.pw.wrong",
                                "That password didn't open this archive. Nothing was changed. Use your 12 recovery words.",
                            ),
                            Failure::NoPasswordSlot => (
                                "restore.pw.none",
                                "This archive was made with an older version: it opens only with its 12 recovery words.",
                            ),
                            _ => (
                                "reopen.wrong",
                                "These words do not open this archive. Nothing was changed. Please check each word and try again.",
                            ),
                        };
                        self.words_note.say("bad", &text(&self.texts, k, fallback));
                        PAGES[6]
                    } else {
                        let one = key == alp_screen::restore_view::ONE_MISSING;
                        self.restore.without_go[1].set_visible(one);
                        let why = if one { self.one_missing() } else { why.clone() };
                        self.restore.fail_line.say("bad", &why);
                        PAGES[10]
                    }
                } else if !self.words_busy.get() && self.restore.auto.replace(false) {
                    // Checked before the password (demo order): open it
                    // now with the same secret and this computer's password.
                    self.restore.pre.set(false);
                    if let Some(w) = self.restore.why.get() {
                        w.set_visible(true);
                    }
                    self.show_restore_form(false);
                    self.restore.show_step(0);
                    self.reopen();
                    PAGES[6]
                } else {
                    self.show_restore_form(true);
                    PAGES[6]
                }
            }
            // The words page and the typing page belong to this step.
            Step::Recovery if visible.as_deref() == Some(PAGES[3]) => PAGES[3],
            Step::Recovery => {
                if !self.rec_paper.is_visible() {
                    self.rec_ask.set_visible(self.asks_password());
                }
                PAGES[2]
            }
            Step::Phone => {
                self.wipe_words();
                // WELCOME HOME! stays until Open Home.
                if visible.as_deref() == Some(PAGES[12]) {
                    PAGES[12]
                } else if self.without_lost() {
                    // No phone can back up to it.
                    self.welcome_home();
                    PAGES[12]
                } else {
                    PAGES[4]
                }
            }
        };
        if let Some(w) = self.stack.child_by_name(want) {
            let (n, of) = self.step_of(want);
            style::set_steps(&w, n, of, &step_words(&self.texts, n, of, step_name(want)));
        }
        if visible.as_deref() != Some(want) {
            self.stack.set_visible_child_name(want);
            // The keyboard starts in the page's first field.
            match want {
                w if w == PAGES[0] => {
                    self.pw1.grab_focus();
                }
                w if w == PAGES[13] => {
                    self.name.grab_focus();
                }
                w if w == PAGES[6] => {
                    if self.restore.pw_field.is_visible() && self.restore.pw_box.is_visible() {
                        self.restore.pw.grab_focus();
                    } else if self.words_form.is_visible() {
                        self.words[0].grab_focus();
                    } else {
                        self.words_go.grab_focus();
                    }
                }
                w if w == PAGES[9] => {
                    self.restore.done_go.grab_focus();
                }
                w if w == PAGES[2] && self.rec_ask.is_visible() => {
                    self.rec_pw.grab_focus();
                }
                w if w == PAGES[2] && self.rec_make.is_visible() => {
                    self.rec_make.grab_focus();
                }
                // Enter presses the page's main button, never a top-bar
                // button that happened to have the keyboard.
                w if w == PAGES[7] => {
                    self.protect_go.grab_focus();
                }
                w if w == PAGES[4] && self.phone_done.is_visible() => {
                    self.phone_done.grab_focus();
                }
                w if w == PAGES[4] => {
                    self.phone_connect.grab_focus();
                }
                _ => {}
            }
        }
        true
    }

    /// The step number of a page and how many steps this person sees
    /// (only the steps they will see are counted: no recovery code when
    /// the files stay open).
    fn step_of(&self, page: &str) -> (usize, usize) {
        let open = self.encrypt.get() == Some(false);
        let of = steps_total(self.place.get(), open);
        (page_step(page, self.place.get(), of), of)
    }

    /// Follows whether the place step is part of this setup.
    pub fn note_state(&self, w: &Value) {
        self.place.set(place_shown(w));
        // Setup v3: the install started here stopped (ALP-INST-401: the
        // disks changed): the photos question again, answers kept.
        let job = &w["install"]["job"];
        if self.installing.get()
            && job["running"].as_bool() == Some(false)
            && let Some(code) = job["result"].as_str()
            && code != "ok"
        {
            let detail = job["detail"].as_str().unwrap_or_default();
            self.install_stopped(&format!(
                "{} {detail} ({code})",
                text(&self.texts, "install.failed", "The install stopped.")
            ));
        }
        if job["result"].as_str() == Some("ok") {
            self.installing.set(false);
        }
        self.choose.set(w["pool"].as_str() == Some("choose"));
        let net = {
            use alp_screen::model::bar::{Bar, Net};
            match Bar::from_state(w).net {
                Net::Cable => self.texts.t("summary.net.cable"),
                Net::Wifi(name, _) => name,
                Net::Off | Net::Waiting => String::new(),
            }
        };
        if self.net_words.replace(net.clone()) != net
            && self.stack.visible_child_name().as_deref() == Some(PAGES[8])
        {
            self.fill_summary();
        }
        let enc = w["archive"]["encrypted"].as_bool() == Some(true);
        self.home_enc.show(Some(enc));
        self.home_gallery
            .set_visible(w["immich"]["state"].as_str() == Some("starting"));
        // A phone paired on the pairing pages and signed in to the photos
        // (ADR 0033 §17) ends the phone step: say so and offer Finish.
        let line = setup::connected_phone(w).map(|name| {
            phone_line(
                &self.texts,
                &name,
                w["phone"]["photos"].as_u64().unwrap_or(0),
            )
        });
        let on = line.is_some();
        let wait = alp_screen::model::pairing::wait(w).filter(|_| !on);
        self.phone_wait
            .set(&wait.map_or_else(String::new, |(key, message)| {
                format!(
                    "{} {}",
                    self.texts.err(&key, &message),
                    self.texts.t("phone.step.wait")
                )
            }));
        self.phone_ok.set(&line.unwrap_or_default());
        if self.phone_done.is_visible() != on {
            self.phone_done.set_visible(on);
            self.phone_connect.set_visible(!on);
            self.phone_later.set_visible(!on);
            if on && self.stack.visible_child_name().as_deref() == Some(PAGES[4]) {
                self.phone_done.grab_focus();
            }
        }
    }

    pub fn handle(&self, m: SetupMsg) {
        let t = &self.texts;
        match m {
            SetupMsg::Password(r) => {
                self.pw_out.set(None);
                self.pw_answered
                    .set(r.is_ok().then(std::time::Instant::now));
                match r {
                    // Saved (the form stays shut, so the password cannot be
                    // set twice). The wait stays until alpd's state moves on
                    // (a state read that has not caught up must not show
                    // the password form or the disk list again), except
                    // for the whole disk: the install pages' own confirm
                    // comes next.
                    Ok(_) => {
                        self.pw_go.set_sensitive(false);
                        self.pw_note.say("ok", &t.t("pw.done"));
                        let enc = self.encrypt.get() == Some(true);
                        let pick = self.chosen.borrow_mut().take().map(|p| p.effective(enc));
                        if let Some(f) = self.after_password.borrow().as_ref() {
                            f(pick);
                        }
                    }
                    // Type it again; the answers given stay.
                    // The restore's password (checked or new): its page again.
                    // No answer: alpd may have saved it. The next state read
                    // tells (still asking for the password, or moved on).
                    Err(e) if self.restore.auto.get() && e.key == "api.unreachable" => {
                        self.restore.lost.set(true);
                        let _ = self.tx.send(Msg::Refresh);
                    }
                    Err(e) if self.restore.auto.get() => {
                        self.restore_pw_failed(&error_text(t, &e));
                    }
                    Err(e) => {
                        self.sending.set(false);
                        self.setup_pw.borrow_mut().take();
                        self.pw_go.set_sensitive(true);
                        self.show_page(PwPage::Password);
                        self.pw_note.say("bad", &error_text(t, &e));
                    }
                }
            }
            SetupMsg::Cancelled(r) => {
                if let Err(e) = r {
                    self.pool_line.say("bad", &error_text(t, &e));
                    self.pool_cancel.set_sensitive(true);
                    self.pool_cancel.set_label(&t.t("common.cancel"));
                }
            }
            SetupMsg::PoolStarted(r) => {
                if let Err(e) = r {
                    // archive.busy: it runs already; the state shows it.
                    if e.key != "archive.busy" {
                        self.pool_line.say("bad", &error_text(t, &e));
                        self.pool_retry.set_visible(true);
                    }
                }
            }
            SetupMsg::TestOld(r, tab, pw) => self.tested_old(r, tab, pw),
            SetupMsg::RpwOld(r, pw) => self.rpw_checked(r, pw),
            SetupMsg::Reopen(r) => {
                self.words_busy.set(false);
                match r {
                    // The job runs; the state shows its progress.
                    // The restored page follows even when the job ends
                    // between two state reads (review S4).
                    Ok(_) => {
                        self.restore.ran.set(true);
                        self.restore.acked.set(false);
                    }
                    Err(e) => {
                        self.words_answered.set(true);
                        self.show_restore_form(true);
                        if self.stack.visible_child_name().as_deref() == Some(PAGES[10]) {
                            self.stack.set_visible_child_name(PAGES[6]);
                        }
                        self.words_go.set_sensitive(true);
                        self.words_form.set_sensitive(true);
                        self.words_note.say("bad", &error_text(t, &e));
                        // A typo: mark that word and go there.
                        if let Some(w) = e.index.and_then(|i| self.words.get(i.wrapping_sub(1))) {
                            w.add_css_class("error");
                            w.grab_focus();
                        }
                    }
                }
            }
            // Words that arrive after the lock are not shown. Nothing was
            // replaced: the old ones work until new ones are typed back.
            SetupMsg::RecoveryMade(Ok(_)) if !self.open.get() => {
                self.rec_make.set_sensitive(true);
                self.rec_note.set("");
            }
            SetupMsg::RecoveryMade(r) => {
                self.rec_make.set_sensitive(true);
                match r {
                    Ok(v) => match (setup::asked(&v), v["words"].as_array()) {
                        (Some(ask), Some(words)) => {
                            self.asked.set(ask);
                            for (i, l) in self.rec_words.iter().enumerate() {
                                l.set_label(words.get(i).and_then(Value::as_str).unwrap_or(""));
                            }
                            self.rec_paper.set_visible(true);
                            self.rec_keep.root.set_visible(true);
                            self.rec_saved.set_visible(true);
                            self.rec_what.root.set_visible(false);
                            self.rec_ask.set_visible(false);
                            self.rec_make.set_visible(false);
                            self.rec_note.set("");
                            self.rec_saved.grab_focus();
                        }
                        _ => self.rec_note.say("bad", &t.err("api.unreachable", "")),
                    },
                    Err(e) => {
                        self.rec_note.say("bad", &error_text(t, &e));
                        // The kept password did not do: ask for it after all.
                        if !self.asks_password() {
                            self.setup_pw.borrow_mut().take();
                            self.rec_ask.set_visible(true);
                            self.rec_pw.grab_focus();
                        }
                    }
                }
            }
            SetupMsg::Committed(r) => {
                self.confirm_go.set_sensitive(true);
                match r {
                    // The state now says the code is set: the phone step.
                    Ok(_) if self.standalone.get() => self.leave_standalone(false),
                    // Setup v3: the state moves on (ready, then restart).
                    Ok(_) if self.install_words.get() => {
                        self.wipe_words();
                        self.stack.set_visible_child_name(PAGES[1]);
                    }
                    Ok(_) => {
                        self.wipe_words();
                        self.stack.set_visible_child_name(PAGES[4]);
                    }
                    Err(e) => {
                        self.confirm_note.say("bad", &error_text(t, &e));
                        if e.key == "recovery.commit_gone" && self.install_words.get() {
                            // New words were made: show them.
                            self.wipe_words();
                            self.stack.set_visible_child_name(PAGES[2]);
                            self.rec_note.say("bad", &error_text(t, &e));
                            self.make_recovery();
                        } else if matches!(
                            e.key.as_str(),
                            "recovery.commit_gone" | "recovery.expired"
                        ) {
                            self.wipe_words();
                            self.stack.set_visible_child_name(PAGES[2]);
                            self.rec_note.say("bad", &error_text(t, &e));
                        }
                    }
                }
            }
            SetupMsg::InstallStarted(r) => {
                if let Err(e) = r {
                    self.install_stopped(&error_text(t, &e));
                }
            }
            SetupMsg::Prepared(r) => {
                if let Err(e) = r {
                    // install.busy / install.prepared: the state shows it.
                    if !matches!(e.key.as_str(), "install.busy" | "install.prepared") {
                        self.ms.at(None);
                        self.prep_refused.set(true);
                        self.pool_line.say("bad", &error_text(t, &e));
                        style::set_button_text(&self.pool_retry, &text(t, "common.back", "Back"));
                        self.install_back.set(true);
                        self.pool_retry.set_visible(true);
                    }
                }
            }
            SetupMsg::InstallFinished(r) => {
                if let Err(e) = r {
                    // Said where the person waits. No way back: the archive on
                    // the installed disk is ready, only the end is asked again.
                    self.show_loading();
                    self.ms.at(None);
                    self.ms.percent(None);
                    self.pool_line.say("bad", &error_text(t, &e));
                    style::set_button_text(&self.pool_retry, &t.t("common.tryagain"));
                    self.finish_failed.set(true);
                    self.pool_retry.set_visible(true);
                }
            }
            SetupMsg::Saved(r) => {
                if let Err(e) = r {
                    self.phone_note.say("bad", &error_text(t, &e));
                    self.rec_note.say("bad", &error_text(t, &e));
                    self.home_note.say("bad", &error_text(t, &e));
                    self.home_go.set_sensitive(true);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts() -> Texts {
        Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap()
    }

    #[test]
    fn steps_have_their_names() {
        let t = texts();
        assert_eq!(
            step_words(&t, 4, 7, step_name(PAGES[0])),
            "Step 4 of 7 · Password"
        );
        assert_eq!(
            step_words(&t, 3, 7, step_name(PAGES[7])),
            "Step 3 of 7 · Protection"
        );
        assert_eq!(
            step_words(&t, 7, 7, step_name(PAGES[4])),
            "Step 7 of 7 · Phone"
        );
        assert_eq!(step_name(PAGES[2]), step_name(PAGES[3]));
        // The archive's name counts with the password.
        assert_eq!(
            step_words(&t, page_step(PAGES[13], true, 9), 9, step_name(PAGES[13])),
            "Step 7 of 9 · Name"
        );
    }

    #[test]
    fn skipped_steps_are_never_counted() {
        // An installed system has no place step; open files no recovery.
        assert_eq!(steps_total(true, false), 9);
        assert_eq!(steps_total(false, false), 8);
        assert_eq!(steps_total(false, true), 7);
    }

    #[test]
    fn steps_follow_the_setup_v3_order() {
        let w = crate::where_page::PAGE;
        // Welcome 1, Network 2, Time zone 3 (its own page, setup v3), place
        // 4, photos' place, encrypt, password, recovery, phone (demo 0.28).
        let stick: Vec<usize> = [w, PAGES[7], PAGES[0], PAGES[2], PAGES[4]]
            .iter()
            .map(|p| page_step(p, true, 9))
            .collect();
        assert_eq!(stick, [5, 6, 7, 8, 9]);
        assert_eq!(page_step(PAGES[1], true, 9), 7);
        // Installed (ADR 0032): photos disks, encrypt, password (archive or
        // old words with it), recovery, phone.
        let inst: Vec<usize> = ["install", PAGES[7], PAGES[0], PAGES[2], PAGES[4]]
            .iter()
            .map(|p| page_step(p, false, 8))
            .collect();
        assert_eq!(inst, [4, 5, 6, 7, 8]);
        assert_eq!(page_step(PAGES[6], false, 8), 6);
        assert_eq!(page_step(PAGES[1], false, 8), 6);
        // Open files: no recovery step, the phone is last.
        assert_eq!(page_step(PAGES[4], true, steps_total(true, true)), 8);
    }

    #[test]
    fn the_last_step_asks_for_a_phone() {
        // Demo 0.28: ALL SET UP, then set up phone backup or skip.
        let t = texts();
        assert_eq!(t.t("phone.step.title"), "ALL SET UP");
        assert_eq!(t.t("phone.step.go"), "Set up phone backup");
        assert_eq!(t.t("phone.step.later"), "Skip for now");
        // WELCOME HOME! counts with it, whatever the number of steps.
        for of in [7, 8, 9] {
            assert_eq!(page_step(PAGES[12], true, of), of);
        }
    }

    #[test]
    fn early_dots_open_their_pages() {
        assert_eq!(early_jump(1), Jump::Welcome);
        assert_eq!(early_jump(2), Jump::Network);
        assert_eq!(early_jump(ZONE_STEP), Jump::Zone);
        assert_eq!(early_jump(4), Jump::Place);
        let t = texts();
        assert_eq!(
            step_words(&t, ZONE_STEP, 9, "setup.name.zone"),
            "Step 3 of 9 · Time zone"
        );
    }

    #[test]
    fn no_password_only_with_open_files() {
        assert_eq!(
            setup_body("secret12", Some(false), true),
            json!({"password": "", "protection": "none"})
        );
        assert_eq!(
            setup_body("secret12", Some(false), false),
            json!({"password": "secret12", "protection": "console"})
        );
        // Never without a password when encrypting.
        assert_eq!(
            setup_body("secret12", Some(true), true),
            json!({"password": "secret12"})
        );
        assert_eq!(
            setup_body("secret12", None, true),
            json!({"password": "secret12"})
        );
    }

    #[test]
    fn the_app_is_named_in_the_phone_note() {
        let t = texts();
        let s = app_note(&t);
        assert!(s.contains(&t.t("phone.app.name")));
        assert!(!s.contains('{'));
    }

    #[test]
    fn a_connected_phone_is_named_with_its_photos() {
        let t = texts();
        let s = phone_line(&t, "SM-S911N", 1234);
        assert!(s.starts_with("Connected: SM-S911N."), "{s}");
        assert!(s.contains("1,234") || s.contains("1234"), "{s}");
        assert!(!s.contains('{'), "{s}");
        let s = phone_line(&t, "", 0);
        assert!(s.starts_with(&t.t("phone.connected")), "{s}");
        assert!(s.ends_with(&t.t("phone.autobackup")), "{s}");
    }
}
