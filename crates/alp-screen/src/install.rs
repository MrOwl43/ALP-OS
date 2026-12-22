// SPDX-License-Identifier: AGPL-3.0-or-later
//! Install pages (0.2.8, ADR 0028 decision 2): choose where the system
//! lives and which disks hold the archive, confirm what is erased, watch
//! the progress. alpd runs the installer; this only shows its answers.
//!
//! - Every connected disk is listed. One that cannot be used is greyed out
//!   with the reason (an operating system, the start stick, too small...).
//! - The confirm page names every disk that will be erased and what is on
//!   it now. When a disk holds files, a strong warning and a slide to the
//!   end are needed before Install (owner decision 2026-11-24).
//! - Install sends the exact list of disks shown; the installer refuses if
//!   it differs from its own plan or if any disk changed meanwhile.
//! - Installing asks only for the system disk (ADR 0032): the photos disks
//!   are chosen on the installed system after the password, on these
//!   pages in their first-start form ([`InstallUi::open_first`]): no disk
//!   ticked keeps the photos on the disk ALPArchive runs from, ticked disks
//!   are erased after the confirm (slide when one holds files).
//! - An old ALP-OS archive disk (plan `0.2.8-reopen-archive.md`) can be
//!   ticked there to open it again with the recovery words. It is never
//!   erased; it cannot be mixed with new archive disks.
//! - 0.3 (demo 0.27/0.28): when alpd sends the disk rules (`offers`), the
//!   disk and photos questions show one card per disk
//!   ([`crate::disk_page`]) instead of the 0.2.9x lists; a card says what
//!   is lost and only picks. In the setup nothing is confirmed here: its
//!   one delete page comes last (setup.rs, UX review 2026-12-22); from
//!   Settings this module's own confirm page asks. A full install with another empty disk inside then asks
//!   "Add a second hard disk?" (second copy by default, or all the space).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc;

use alp_screen::api::{ApiError, Client};
use alp_screen::disk_cards::{self, Page, StickPick, StickWay};
use alp_screen::i18n::Texts;
use alp_screen::model::install::{self, Disk, Job, Plan};
use alp_screen::model::place::Erasable;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::Msg;
use crate::style::{self, Tone};

pub enum InstallMsg {
    Disks(Result<Value, ApiError>),
    Plan(Result<Value, ApiError>),
    Started(Result<Value, ApiError>),
}

/// The user's choice, as alpd's `install/plan` takes it.
#[derive(Debug, Clone, Default, PartialEq)]
struct Choice {
    /// `None`: keep running from the start stick.
    system: Option<String>,
    data: Vec<String>,
    /// Old archive disks to open again (never erased).
    reopen: Vec<String>,
    /// First start of the installed system (ADR 0032): only the photos
    /// disks; none ticked keeps them on the disk ALPArchive runs from.
    first_start: bool,
    /// The disk whose Windows or macOS deleting is part of the pick
    /// (0.3, confirmed on the delete page; alp-installer refuses any other disk).
    delete_os: Option<String>,
    /// Two archive disks as one big space instead of a second copy
    /// (owner 2026-12-21: the second copy is the default).
    all_space: bool,
    /// Keeping the stick: a stick card says whether its disk is inside the
    /// computer (scenario C) or not (Live); `None`: see `InstallUi::body`.
    internal: Option<bool>,
}

/// Keeping the stick: are the new disks inside the computer? The setup's
/// way when there is one, else the disks' own kind when they all agree
/// (`None`: not known or mixed; alpd then refuses).
fn keep_internal(from_way: Option<bool>, kinds: &[Option<bool>]) -> Option<bool> {
    if from_way.is_some() {
        return from_way;
    }
    let first = (*kinds.first()?)?;
    kinds.iter().all(|k| *k == Some(first)).then_some(first)
}

impl Choice {
    fn json(&self) -> Value {
        let mut v = match &self.system {
            _ if self.first_start => json!({"first_start": true, "data": self.data}),
            // Installing: the system disk and the photos disks, all
            // chosen before installing (setup v3, ADR 0034); none ticked
            // keeps the photos on the system disk.
            Some(s) => json!({"system": s, "data": self.data}),
            None => json!({"system": null, "keep_running": true, "data": self.data}),
        };
        if !self.reopen.is_empty() {
            v["reopen"] = json!(self.reopen);
        }
        if let Some(d) = &self.delete_os {
            v["delete_os"] = json!(d);
        }
        if self.all_space && self.data.len() == 2 {
            v["space"] = json!("all");
        }
        v
    }
}

/// One question per page (UX review 0.2.86, P1 setup 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    /// "Where should ALPArchive run?": install, or keep the stick.
    Place,
    /// "Which disk should ALPArchive go on?"
    System,
    /// "Where should your photos be kept?"
    Photos,
    /// "Add a second hard disk?" (demo 0.28): after an archive card, in a
    /// full install with another empty disk inside.
    Second,
    /// "Find the best option for me" (S5): alp-installer's advice.
    Best,
}

/// How ALP-OS is set up (demo 0.27 "How do you want to set up ALP-OS and
/// Archive?"). Every way but `Full` keeps running from the USB stick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Way {
    /// "Install on this computer": ALP-OS on its own disk.
    #[default]
    Full,
    /// ALP-OS Live Archive: run from the stick, archive on another disk.
    Live,
    /// "Restore an ALP-Archive": run from the stick with an old archive.
    Restore,
    /// "Keep ALP-Archive inside this computer" (scenario C): run from the
    /// stick, archive on the disk inside.
    Internal,
    /// ALP-OS Live Portable: one tidy folder on a disk (nothing deleted).
    Portable,
}

impl Way {
    /// The way of a "Find the best option" choice (`best_option` keys).
    pub fn from_best(key: &str) -> Option<Way> {
        match key {
            "full" => Some(Way::Full),
            "live" => Some(Way::Live),
            "internal" => Some(Way::Internal),
            _ => None,
        }
    }
}

/// Why the disk list is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Settings > Advanced: install, or keep the stick with new disks.
    Settings,
    /// The setup's place step: install, or keep running from the stick
    /// (then no disk is chosen here; owner 2026-11-29).
    Setup,
    /// From the Where page with encryption: the stick is kept and whole
    /// disks are erased for a protected pool.
    Pool,
    /// First start of the installed system (ADR 0032): where the photos
    /// are kept (this disk, other disks, or an old archive).
    FirstStart,
    /// Setup v3 (ADR 0034): installing from the setup, after the password:
    /// where the photos are kept (this disk or other disks). The pages
    /// only ask; the disks are erased on the loading page (setup.rs).
    SetupPhotos,
}

/// The first start's photos choice, confirmed on these pages before the
/// password is sent (setup.rs sends it right after, `start_first`).
#[derive(Debug, Clone, PartialEq)]
pub struct DisksPick {
    /// The `install/plan` body.
    pub choice: Value,
    /// The disks the plan erases, as it saw them (the delete page names
    /// them and checks them again, setup.rs).
    pub erase: Vec<Erasable>,
    /// The plan's `confirm_token`.
    pub token: String,
    /// The space for photos and what a broken disk means, for "Ready to
    /// set up" (empty: chosen later).
    pub room: String,
}

impl DisksPick {
    /// The disks as `install/start` takes them (`confirm_erase`).
    pub fn names(&self) -> Vec<String> {
        self.erase.iter().map(|e| e.disk.clone()).collect()
    }
}

/// Told why an erase could not start ([`InstallUi::on_erase_failed`]).
pub type WhyHook = Box<dyn Fn(String)>;

/// Gets a stick card's answer ([`InstallUi::on_stick_pick`]).
pub type StickPickHook = Box<dyn Fn(StickPick)>;

/// Gets the first start's answer ([`InstallUi::on_first_pick`]).
pub type FirstPickHook = Box<dyn Fn(Option<DisksPick>)>;

pub struct InstallUi {
    /// Back from the choose page during the first setup (wired in
    /// main.rs: the Network step); from Settings it goes home.
    pub back: RefCell<Option<Box<dyn Fn()>>>,
    /// "Keep running from this USB stick" in the setup's place step (wired
    /// in main.rs: on to the protect page; nothing is installed or erased).
    pub on_keep: RefCell<Option<Box<dyn Fn()>>>,
    /// Back from the pool's disk list to the Where page (main.rs).
    pub back_pool: RefCell<Option<Box<dyn Fn()>>>,
    /// A card of the stick's setup (Live Archive, inside this computer,
    /// Restore) was picked before the password is sent; wired in main.rs
    /// to setup.rs, which asks the password, then "Ready to set up".
    pub on_stick_pick: RefCell<Option<StickPickHook>>,
    /// The stick's cards are open again after the password was saved (a
    /// pick could not be applied): a card's button applies at once.
    stick_after_pw: std::cell::Cell<bool>,
    /// The erase under way came from a stick card (its failure shows the
    /// cards again, never the old Where list).
    card_erase: std::cell::Cell<bool>,
    /// The restore picked on a stick card, planned again right after the
    /// password is sent and started when the plan erases nothing
    /// ([`InstallUi::reopen_picked`]).
    pending_reopen: RefCell<Option<String>>,
    /// A stick card's pick being checked with a plan before it is kept
    /// ([`disk_cards::stick_plan_check`]).
    pending_card: RefCell<Option<StickPick>>,
    /// What the last stick pick applied after the password was: a restore
    /// (`true`) or a disk prepared (`false`). After a failure only a pick
    /// of the same kind applies (the protection answer was given for it).
    stick_kind: std::cell::Cell<Option<bool>>,
    /// With a restore: was that old archive encrypted? The saved index is
    /// encrypted only for an encrypted one, so after a failure an encrypted
    /// archive never follows a plain one (review B2: its key would lie
    /// readable on the stick), nor the other way round.
    stick_enc: std::cell::Cell<Option<bool>>,
    /// The first start's answer before the password is sent (`None`:
    /// Back to the password page). Wired in main.rs to setup.rs.
    pub on_first_pick: RefCell<Option<FirstPickHook>>,
    /// Setup v3: the disk ALPArchive goes on was picked (nothing is
    /// planned or erased yet; the password page comes next). main.rs.
    pub on_system_pick: RefCell<Option<crate::setup::NameHook>>,
    /// The disks the single list's answer erases (one, or two with the
    /// second copy), confirmed on the "Ready to set up" page: planned again
    /// right after the password is sent and started at once when the plan
    /// is what was confirmed ([`InstallUi::erase_picked`]).
    pending_erase: RefCell<Option<Vec<Erasable>>>,
    /// An erase started that way is running its start request.
    auto_start: std::cell::Cell<bool>,
    /// That erase could not start (alpd's words): wired in main.rs to the
    /// setup, which shows the Where page again with the reason.
    pub on_erase_failed: RefCell<Option<WhyHook>>,
    /// That erase started: the setup stops waiting; the progress shows.
    pub on_erase_started: RefCell<Option<Box<dyn Fn()>>>,
    /// Setup v3: the system disk picked in the setup, for the photos page.
    setup_system: RefCell<Option<String>>,
    /// First start, password not sent yet: the pages only ask.
    pre: std::cell::Cell<bool>,
    progress_title: gtk4::Label,
    /// The 0.3 cards (alpd sent the disk rules), drawn in `cards_group`.
    cards: Rc<crate::disk_page::DiskPage>,
    cards_group: adw::PreferencesGroup,
    cards_on: std::cell::Cell<bool>,
    /// The system disk picked with "Delete Windows and install ALP-OS"
    /// (kept for the photos question after the password). Never cleared:
    /// it is only used for the same disk (`fresh_choice`, `card_picked`,
    /// `show_view`), and a new step 1 pick replaces it.
    system_delete: RefCell<Option<String>>,
    /// "Add a second hard disk?": the disks, and the two ways to use them.
    second_group: adw::PreferencesGroup,
    second_rows: RefCell<Vec<(String, adw::ActionRow, gtk4::CheckButton)>>,
    space_group: adw::PreferencesGroup,
    mirror: gtk4::CheckButton,
    all_space: gtk4::CheckButton,
    mode: std::cell::Cell<Mode>,
    view: std::cell::Cell<View>,
    title: gtk4::Label,
    refresh: gtk4::Button,
    place_group: adw::PreferencesGroup,
    place_install: gtk4::CheckButton,
    place_keep: gtk4::CheckButton,
    /// The other ways (Restore, and under More options: inside this
    /// computer, Portable), in the same group as Install and Live.
    place_ways: Vec<(Way, gtk4::CheckButton)>,
    way: std::cell::Cell<Way>,
    best_row: adw::ActionRow,
    /// The advice alpd sent with the disk list (`best`), and its page.
    best: RefCell<Value>,
    best_group: adw::PreferencesGroup,
    best_rows: RefCell<Vec<adw::ActionRow>>,
    keep_os: gtk4::Switch,
    keep_os_row: adw::ActionRow,
    /// System disk round buttons by name (to keep a choice over Refresh).
    system_checks: RefCell<Vec<(String, gtk4::CheckButton)>>,
    cancel: gtk4::Button,
    texts: Rc<Texts>,
    client: Arc<Client>,
    tx: mpsc::Sender<Msg>,
    stack: gtk4::Stack,
    // Choose page.
    choose: adw::PreferencesPage,
    system_group: adw::PreferencesGroup,
    data_group: adw::PreferencesGroup,
    reopen_group: adw::PreferencesGroup,
    /// The archive would be kept on an SSD or USB system disk.
    on_system: style::Note,
    /// Its "?", with the reason.
    on_system_help: style::Help,
    rows: RefCell<Vec<adw::ActionRow>>,
    /// Archive disk rows by name: the system disk cannot also be one.
    data_checks: RefCell<Vec<(String, adw::ActionRow, gtk4::CheckButton)>>,
    /// Old archive disk rows: ticking one keeps new archive disks out.
    reopen_checks: RefCell<Vec<(adw::ActionRow, gtk4::ToggleButton)>>,
    /// The disk list last shown (names the kept disks on the confirm page).
    disks: RefCell<Vec<Disk>>,
    /// "Keep running from this USB stick" is picked.
    keep_running: std::cell::Cell<bool>,
    choice: Rc<RefCell<Choice>>,
    next: gtk4::Button,
    choose_note: gtk4::Label,
    // Confirm page.
    erase_group: adw::PreferencesGroup,
    erase_rows: RefCell<Vec<adw::ActionRow>>,
    kept_group: adw::PreferencesGroup,
    summary: gtk4::Label,
    warning: style::Note,
    slide: gtk4::Scale,
    slide_hint: gtk4::Label,
    go: gtk4::Button,
    confirm_note: gtk4::Label,
    shown: RefCell<Vec<String>>,
    /// The plan's `confirm_token` for the plan on the Confirm page.
    token: RefCell<String>,
    // Progress page.
    bar: gtk4::ProgressBar,
    step: gtk4::Label,
    done: gtk4::Button,
}

fn text(t: &Texts, key: &str, fallback: &str) -> String {
    let s = t.t(key);
    if s == key { fallback.to_string() } else { s }
}

/// An install page: a heading with an icon, the list, and the buttons in a
/// bar along the bottom.
fn page_with(
    head: (&str, Tone, &str),
    page: &adw::PreferencesPage,
    buttons: &[&gtk4::Widget],
) -> (gtk4::Box, gtk4::Label) {
    let b = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .build();
    let (icon, tone, title) = head;
    // "Step n of N · name" as on the centred setup pages (UX gate 0.2.87);
    // shown only during the first setup ([`InstallUi::sync_steps`]).
    let steps = style::steps(1, 1, "");
    steps.set_visible(false);
    steps.set_margin_top(style::px(18));
    b.append(&steps);
    let top = gtk4::Box::builder()
        .spacing(style::px(14))
        .css_classes(["window-title"])
        .build();
    top.append(&style::chip(icon, tone, 24));
    let title = style::text(title, &["title-2"], false);
    top.append(&title);
    b.append(&top);
    // The same card as the other setup pages (owner, 0.2.87): centred,
    // as tall as its list needs (at least `.setup-list`'s height), the
    // list scrolling inside it.
    page.set_vexpand(true);
    page.add_css_class("setup-list");
    b.append(page);
    let bar = gtk4::Box::builder()
        .spacing(style::px(12))
        .css_classes(["footer-bar"])
        .build();
    // A widget marked `start` sits at the left end (Refresh).
    for w in buttons.iter().filter(|w| w.has_css_class("start")) {
        bar.append(*w);
    }
    let fill = gtk4::Box::builder().hexpand(true).build();
    bar.append(&fill);
    for w in buttons.iter().filter(|w| !w.has_css_class("start")) {
        bar.append(*w);
    }
    b.append(&bar);
    // In a light window over the wallpaper, buttons along its bottom.
    let outer = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .build();
    let w = style::window(&b, style::SETUP_W);
    w.set_vexpand(false);
    w.set_valign(gtk4::Align::Center);
    outer.set_valign(gtk4::Align::Center);
    outer.set_vexpand(true);
    outer.append(&w);
    (outer, title)
}

/// The disk's kind as a small badge before its name (owner, 2026-11-25:
/// each row first says what it is).
fn kind_badge(t: &Texts, kind: &str) -> Option<gtk4::Label> {
    let (key, en) = match kind {
        "ssd" => ("disk.kind.ssd", "SSD"),
        "hdd" => ("disk.kind.hdd", "HDD"),
        "usb" => ("disk.kind.usb", "USB"),
        "card" => ("disk.kind.card", "Card"),
        _ => return None,
    };
    let l = gtk4::Label::builder()
        .label(text(t, key, en))
        .css_classes(["kind-badge", &format!("kind-{kind}")])
        .valign(gtk4::Align::Center)
        .build();
    Some(l)
}

/// Why this kind of disk is not the best home for the archive (kept for
/// many years); `None` for a hard disk or an unknown kind.
fn kind_advice(t: &Texts, kind: &str) -> Option<String> {
    match kind {
        "ssd" => Some(text(
            t,
            "install.kind.ssd",
            "SSDs are not the best place to keep files for many years. A hard disk (HDD) is better for the archive.",
        )),
        "usb" | "card" => Some(text(
            t,
            "install.kind.usb",
            "USB disks, sticks and cards are easy to unplug by mistake and wear out sooner. A hard disk (HDD) inside the computer is better for the archive.",
        )),
        _ => None,
    }
}

/// One short verdict with an icon and a "?" for the reason: good for the
/// archive (a hard disk) or not recommended (SSD, USB, card).
fn advice(t: &Texts, kind: &str) -> Option<gtk4::Box> {
    let (icon, tone, short, more) = match kind {
        "hdd" => (
            "object-select-symbolic",
            Tone::Ok,
            text(t, "install.kind.good", "Recommended"),
            text(
                t,
                "install.kind.hdd",
                "Hard disks are made for keeping many files for many years.",
            ),
        ),
        _ => (
            "dialog-warning-symbolic",
            Tone::Warn,
            text(t, "install.kind.not", "Not recommended"),
            kind_advice(t, kind)?,
        ),
    };
    let b = gtk4::Box::builder()
        .spacing(style::px(6))
        .valign(gtk4::Align::Center)
        .build();
    let i = style::icon(icon, 16);
    tone.apply(&i);
    let l = gtk4::Label::builder()
        .label(&short)
        .css_classes(["advice", tone.class()])
        .build();
    b.append(&i);
    b.append(&l);
    b.append(&style::Help::new(&more, &format!("{short}: {more}")).button);
    Some(b)
}

/// The icon for a disk: a USB disk or stick, or a disk inside.
fn disk_icon(usb: bool) -> gtk4::Image {
    style::chip(
        if usb {
            "media-removable-symbolic"
        } else {
            "drive-harddisk-symbolic"
        },
        if usb { Tone::Violet } else { Tone::Teal },
        20,
    )
}

impl InstallUi {
    /// VM tests only (main.rs `setup_press`): Next or Back, only when a
    /// person could press it.
    pub fn test_press(&self, next: bool) -> bool {
        let b = if next { &self.next } else { &self.cancel };
        if !b.is_sensitive() || !b.is_visible() {
            return false;
        }
        b.emit_clicked();
        true
    }

    /// Builds the three pages into `stack` (`install`, `install-confirm`,
    /// `install-progress`); `home` is where Back and Cancel go.
    pub fn new(
        texts: Rc<Texts>,
        client: Arc<Client>,
        tx: mpsc::Sender<Msg>,
        stack: &gtk4::Stack,
    ) -> Rc<Self> {
        let t = &texts;
        // Choose.
        let choose = adw::PreferencesPage::new();
        // 1. How it is set up (demo 0.27 "where"): find the best option,
        // or choose: install, Live, restore; more options below.
        let place_group = adw::PreferencesGroup::builder()
            .description(text(
                t,
                "install.how.sub",
                "Not sure? We can check this computer and suggest a setup.",
            ))
            .build();
        let best_row = adw::ActionRow::builder()
            .title(text(t, "install.best", "Find the best option for me"))
            .subtitle(text(
                t,
                "install.best.d",
                "We look at this computer and the disks plugged in. Nothing is changed.",
            ))
            .subtitle_lines(0)
            .activatable(true)
            .build();
        best_row.add_prefix(&style::chip("system-search-symbolic", Tone::Blue, 24));
        best_row.add_suffix(&style::chip_label(
            &text(t, "install.best.rec", "Recommended"),
            "chip-ok",
        ));
        best_row.add_suffix(&style::icon("go-next-symbolic", 16));
        best_row.add_css_class("big-choice");
        place_group.add(&best_row);
        let place_install = gtk4::CheckButton::new();
        let place_keep = gtk4::CheckButton::new();
        place_keep.set_group(Some(&place_install));
        let way_row = |check: &gtk4::CheckButton,
                       icon: &str,
                       tone: Tone,
                       kind: (&str, &str),
                       title: (&str, &str),
                       sub: (&str, &str),
                       help: (&str, &str)| {
            let row = adw::ActionRow::builder()
                .title(text(t, title.0, title.1))
                .subtitle(format!(
                    "{} \u{b7} {}",
                    text(t, kind.0, kind.1),
                    text(t, sub.0, sub.1)
                ))
                .subtitle_lines(0)
                .build();
            row.add_prefix(&style::chip(icon, tone, 24));
            row.add_prefix(check);
            row.set_activatable_widget(Some(check));
            let h = style::Help::new("", &text(t, help.0, help.1));
            row.add_suffix(&h.button);
            row.add_css_class("big-choice");
            row
        };
        let install_row = way_row(
            &place_install,
            "computer-symbolic",
            Tone::Blue,
            ("install.way.full.k", "Full installation"),
            ("install.way.full", "Install on this computer"),
            ("install.way.full.d", "ALP-OS replaces what is on one disk."),
            (
                "install.way.full.q",
                "ALP-OS takes over one disk in this computer. From then on, the computer runs only ALP-OS.",
            ),
        );
        let keep_row = way_row(
            &place_keep,
            "media-removable-symbolic",
            Tone::Ok,
            ("install.way.live.k", "ALP-OS Live"),
            ("install.way.live", "Run from the USB stick"),
            ("install.way.live.d", "Nothing is installed."),
            (
                "install.way.live.q",
                "The USB stick works like a key. Plug it in and ALP-OS starts. Take it out and your computer is just as before.",
            ),
        );
        let restore = gtk4::CheckButton::new();
        restore.set_group(Some(&place_install));
        let restore_row = way_row(
            &restore,
            "document-open-recent-symbolic",
            Tone::Warn,
            ("install.way.restore.k", "Restore an archive"),
            ("install.way.restore", "Restore an ALP-Archive"),
            (
                "install.way.restore.d",
                "Bring back an old or lost ALP-Archive.",
            ),
            (
                "install.way.restore.q",
                "Choose this if you used ALP-OS before, for example on a computer that broke.",
            ),
        );
        for r in [&install_row, &keep_row, &restore_row] {
            place_group.add(r);
        }
        // More options: the archive inside this computer, and Portable.
        let more = adw::ExpanderRow::builder()
            .title(text(t, "install.way.more", "More options"))
            .build();
        let internal = gtk4::CheckButton::new();
        internal.set_group(Some(&place_install));
        let internal_row = way_row(
            &internal,
            "drive-harddisk-symbolic",
            Tone::Bad,
            ("install.way.internal.k", "ALP-OS Live (internal disk)"),
            (
                "install.way.internal",
                "Keep ALP-Archive inside this computer",
            ),
            (
                "install.way.internal.d",
                "Your archive lives on the computer\u{2019}s internal disk.",
            ),
            (
                "install.way.internal.q",
                "Your photos live on the disk inside this computer. ALP-OS stays on the USB stick, so the computer needs the stick to start.",
            ),
        );
        let portable = gtk4::CheckButton::new();
        portable.set_group(Some(&place_install));
        let portable_row = way_row(
            &portable,
            "folder-symbolic",
            Tone::Violet,
            ("install.way.portable.k", "ALP-OS Live Portable"),
            ("install.way.portable", "ALP-Portable"),
            (
                "install.way.portable.d",
                "A well-organised folder you can easily use on other devices.",
            ),
            (
                "install.way.portable.q",
                "For moving files quickly. You get one neat folder, but no gallery, no lock and no earlier versions.",
            ),
        );
        more.add_row(&internal_row);
        more.add_row(&portable_row);
        place_group.add(&more);
        let place_ways = vec![
            (Way::Restore, restore),
            (Way::Internal, internal),
            (Way::Portable, portable),
        ];
        // "Find the best option for me": the advice, recommended first.
        let best_group = adw::PreferencesGroup::builder().visible(false).build();
        let keep_os = gtk4::Switch::builder().valign(gtk4::Align::Center).build();
        let keep_os_row = adw::ActionRow::builder()
            .title(text(
                t,
                "install.best.keep",
                "Keep the system on this computer?",
            ))
            .subtitle(text(
                t,
                "install.best.keep.d",
                "Then ALP-OS runs from the USB stick and nothing on this computer is deleted.",
            ))
            .subtitle_lines(0)
            .build();
        keep_os_row.add_suffix(&keep_os);
        keep_os_row.set_activatable_widget(Some(&keep_os));
        best_group.add(&keep_os_row);
        // 2. The disk for ALPArchive.
        let system_group = adw::PreferencesGroup::builder()
            .description(text(
                t,
                "install.system.sub2",
                "This disk is erased. Grey disks hold another system or cannot be used; they are never touched.",
            ))
            .visible(false)
            .build();
        // 3. The photos: old archives on top, then the disks.
        let reopen_group = adw::PreferencesGroup::builder()
            .title(text(t, "install.reopen.title2", "Open your old archive"))
            .description(text(
                t,
                "install.reopen.sub",
                "Tick a disk to open it again with your recovery words after the restart. It is never erased.",
            ))
            .visible(false)
            .build();
        let data_group = adw::PreferencesGroup::builder()
            .title(text(t, "install.data.title2", "New disks for your photos"))
            .description(text(
                t,
                "install.data.sub2",
                "Ticked disks are erased. With none ticked, your photos stay on the ALPArchive disk. Two or more disks keep a copy on each (mirroring).",
            ))
            .visible(false)
            .build();
        let on_system = style::Note::new("warn", "");
        let on_system_help = style::Help::new("", "");
        on_system.root.append(&on_system_help.button);
        let note_group = adw::PreferencesGroup::new();
        note_group.add(&on_system.root);
        // 0.3 cards: the DiskPage reports to the InstallUi made below.
        let target: Rc<RefCell<std::rc::Weak<InstallUi>>> =
            Rc::new(RefCell::new(std::rc::Weak::new()));
        let cards = crate::disk_page::DiskPage::embedded(texts.clone(), {
            let target = target.clone();
            Rc::new(move |disk: &str, action: &Value| {
                if let Some(u) = target.borrow().upgrade() {
                    u.card_picked(disk, action);
                }
            })
        });
        let cards_group = adw::PreferencesGroup::builder().visible(false).build();
        cards_group.add(&cards.root);
        // "Add a second hard disk?" (demo 0.28).
        let second_group = adw::PreferencesGroup::builder().visible(false).build();
        let space_group = adw::PreferencesGroup::builder().visible(false).build();
        let mirror = gtk4::CheckButton::new();
        let all_space = gtk4::CheckButton::new();
        all_space.set_group(Some(&mirror));
        mirror.set_active(true);
        let mirror_row = adw::ActionRow::builder()
            .title(text(t, "install.two.mirror", "Keep a second copy (safer)"))
            .subtitle(text(
                t,
                "install.two.mirror.d",
                "Both disks hold the same photos and files.",
            ))
            .subtitle_lines(0)
            .build();
        mirror_row.add_prefix(&mirror);
        mirror_row.set_activatable_widget(Some(&mirror));
        let space_help = style::Help::new(
            "",
            &text(
                t,
                "install.two.all.help",
                "If one disk breaks, the files on it are lost.",
            ),
        );
        let all_row = adw::ActionRow::builder()
            .title(text(t, "install.two.all", "Use all the space"))
            .subtitle(text(
                t,
                "install.two.all.d",
                "You get the space of both disks.",
            ))
            .subtitle_lines(0)
            .build();
        all_row.add_prefix(&all_space);
        all_row.add_suffix(&space_help.button);
        all_row.set_activatable_widget(Some(&all_space));
        for r in [&mirror_row, &all_row] {
            r.add_css_class("big-choice");
            space_group.add(r);
        }
        choose.add(&place_group);
        choose.add(&best_group);
        choose.add(&cards_group);
        choose.add(&second_group);
        choose.add(&space_group);
        choose.add(&system_group);
        choose.add(&reopen_group);
        choose.add(&data_group);
        choose.add(&note_group);
        let choose_note = gtk4::Label::builder()
            .css_classes(["error"])
            .wrap(true)
            .build();
        let cancel = gtk4::Button::builder()
            .label(text(t, "common.cancel", "Cancel"))
            .css_classes(["pill"])
            .build();
        let next = style::button(
            "go-next-symbolic",
            &text(t, "common.continue", "Continue"),
            &["suggested-action", "pill"],
        );
        next.set_sensitive(false);
        // Asks alpd for the disk list again (a disk plugged in late).
        let refresh = style::button(
            "view-refresh-symbolic",
            &text(t, "install.refresh", "Refresh"),
            &["pill", "start"],
        );
        let (choose_box, title) = page_with(
            (
                "drive-harddisk-symbolic",
                Tone::Teal,
                &text(t, "install.place.title", "Where should ALPArchive run?"),
            ),
            &choose,
            &[
                refresh.upcast_ref(),
                choose_note.upcast_ref(),
                cancel.upcast_ref(),
                next.upcast_ref(),
            ],
        );

        // Confirm.
        let confirm = adw::PreferencesPage::new();
        let erase_group = adw::PreferencesGroup::builder()
            .title(text(t, "install.erase.title", "These disks will be erased"))
            .build();
        let kept_group = adw::PreferencesGroup::builder()
            .title(text(
                t,
                "install.kept.title",
                "These disks are opened again, not erased",
            ))
            .visible(false)
            .build();
        confirm.add(&erase_group);
        confirm.add(&kept_group);
        let summary = gtk4::Label::builder().wrap(true).xalign(0.0).build();
        let warning = style::Note::new(
            "bad",
            &text(
                t,
                "install.erase.files",
                "Files on these disks will be deleted for good. Copy anything you need first.",
            ),
        );
        let slide = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, 0.0, 100.0, 1.0);
        style::hold_to_confirm(&slide);
        slide.set_draw_value(false);
        let slide_hint = gtk4::Label::builder()
            .label(text(
                t,
                "install.slide",
                "Slide all the way to the right to erase them",
            ))
            .css_classes(["dim-label"])
            .xalign(0.0)
            .build();
        let extra = adw::PreferencesGroup::new();
        let col = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .build();
        col.append(&summary);
        col.append(&warning.root);
        col.append(&slide);
        col.append(&slide_hint);
        extra.add(&col);
        confirm.add(&extra);
        let confirm_note = gtk4::Label::builder()
            .css_classes(["error"])
            .wrap(true)
            .build();
        // The erase page has a slide: a large Cancel (owner 2026-12-12).
        let back = style::button(
            "window-close-symbolic",
            &text(t, "common.cancel", "Cancel"),
            &["pill", "cancel-big"],
        );
        let go = style::button(
            "edit-delete-symbolic",
            &text(t, "install.go", "Erase and install"),
            &["destructive-action", "pill"],
        );
        go.set_sensitive(false);
        let (confirm_box, _) = page_with(
            (
                "dialog-warning-symbolic",
                Tone::Warn,
                &text(t, "install.check", "Check before erasing"),
            ),
            &confirm,
            &[
                confirm_note.upcast_ref(),
                back.upcast_ref(),
                go.upcast_ref(),
            ],
        );

        // Progress.
        let bar = gtk4::ProgressBar::builder().show_text(true).build();
        let step = style::text("", &["lead"], true);
        let done = gtk4::Button::builder()
            .css_classes(["pill", "suggested-action"])
            .visible(false)
            .halign(gtk4::Align::Center)
            .build();
        let progress_title = style::text(
            &text(t, "install.progress.title", "Installing ALPArchive"),
            &["title-1"],
            true,
        );
        let progress = style::scroll(&style::panel(
            &[
                style::hero("drive-harddisk-symbolic", Tone::Teal).upcast_ref(),
                progress_title.upcast_ref(),
                bar.upcast_ref(),
                step.upcast_ref(),
                done.upcast_ref(),
            ],
            crate::style::SETUP_W,
        ));
        stack.add_named(&choose_box, Some("install"));
        stack.add_named(&confirm_box, Some("install-confirm"));
        stack.add_named(&progress, Some("install-progress"));

        let ui = Rc::new(InstallUi {
            back: RefCell::new(None),
            on_keep: RefCell::new(None),
            back_pool: RefCell::new(None),
            pending_erase: RefCell::new(None),
            on_stick_pick: RefCell::new(None),
            stick_after_pw: std::cell::Cell::new(false),
            card_erase: std::cell::Cell::new(false),
            pending_reopen: RefCell::new(None),
            pending_card: RefCell::new(None),
            stick_kind: std::cell::Cell::new(None),
            stick_enc: std::cell::Cell::new(None),
            auto_start: std::cell::Cell::new(false),
            on_erase_failed: RefCell::new(None),
            on_erase_started: RefCell::new(None),
            on_first_pick: RefCell::new(None),
            on_system_pick: RefCell::new(None),
            setup_system: RefCell::new(None),
            pre: std::cell::Cell::new(false),
            progress_title,
            cards,
            cards_group,
            cards_on: std::cell::Cell::new(false),
            system_delete: RefCell::new(None),
            second_group,
            second_rows: RefCell::new(Vec::new()),
            space_group,
            mirror: mirror.clone(),
            all_space: all_space.clone(),
            mode: std::cell::Cell::new(Mode::Settings),
            view: std::cell::Cell::new(View::Place),
            title,
            refresh: refresh.clone(),
            place_group,
            place_install: place_install.clone(),
            place_keep: place_keep.clone(),
            place_ways: place_ways.clone(),
            way: std::cell::Cell::new(Way::Full),
            best_row: best_row.clone(),
            best: RefCell::new(Value::Null),
            best_group,
            best_rows: RefCell::new(Vec::new()),
            keep_os: keep_os.clone(),
            keep_os_row,
            system_checks: RefCell::new(Vec::new()),
            cancel: cancel.clone(),
            texts,
            client,
            tx,
            stack: stack.clone(),
            choose,
            system_group,
            data_group,
            reopen_group,
            on_system,
            on_system_help,
            rows: RefCell::new(Vec::new()),
            data_checks: RefCell::new(Vec::new()),
            reopen_checks: RefCell::new(Vec::new()),
            keep_running: std::cell::Cell::new(false),
            disks: RefCell::new(Vec::new()),
            choice: Rc::new(RefCell::new(Choice::default())),
            next: next.clone(),
            choose_note,
            erase_group,
            erase_rows: RefCell::new(Vec::new()),
            kept_group,
            summary,
            warning,
            slide: slide.clone(),
            slide_hint,
            go: go.clone(),
            confirm_note,
            shown: RefCell::new(Vec::new()),
            token: RefCell::new(String::new()),
            bar,
            step,
            done: done.clone(),
        });

        *target.borrow_mut() = Rc::downgrade(&ui);
        {
            let u = ui.clone();
            cancel.connect_clicked(move |_| {
                if u.view.get() == View::Place && u.full_closed() {
                    return;
                }
                match (u.view.get(), u.mode.get()) {
                    // Back from "Add a second hard disk?" to the cards.
                    (View::Second, _) => {
                        u.show_view(View::Photos);
                        return;
                    }
                    (View::Best, _) => {
                        u.show_view(View::Place);
                        return;
                    }
                    (_, Mode::FirstStart | Mode::SetupPhotos) => {
                        // Before the password is sent: back to it.
                        if u.pre.get()
                            && let Some(f) = u.on_first_pick.borrow().as_ref()
                        {
                            f(None);
                        }
                        return;
                    }
                    (_, Mode::Pool) | (View::Place, _) => {}
                    (View::Photos, _) if !u.keep_running.get() => {
                        u.show_view(View::System);
                        return;
                    }
                    _ => {
                        u.show_view(View::Place);
                        return;
                    }
                }
                let back = match u.mode.get() {
                    Mode::Setup => u.back.borrow(),
                    Mode::Pool => u.back_pool.borrow(),
                    Mode::FirstStart | Mode::SetupPhotos => return,
                    Mode::Settings => {
                        u.stack.set_visible_child_name("home");
                        return;
                    }
                };
                match back.as_ref() {
                    Some(f) => f(),
                    None => u.stack.set_visible_child_name("home"),
                }
            });
            let u = ui.clone();
            back.connect_clicked(move |_| {
                // A stick card confirmed here: its cards again, still able
                // to pick another disk.
                if u.stick_after_pw.get() {
                    u.show_stick_failure("");
                } else {
                    u.stack.set_visible_child_name("install");
                }
            });
        }
        {
            let u = ui.clone();
            next.connect_clicked(move |_| u.advance());
        }
        ui.wire_rest(&refresh, &place_install, &place_keep, &slide, &go, &done);
        ui
    }

    /// Next: the next question, or the plan for the answers given.
    fn advance(self: &Rc<Self>) {
        let u = self;
        {
            {
                match u.view.get() {
                    // Keeping the stick in the setup: nothing to plan or
                    // erase; the photos' disk is chosen after the password.
                    // 0.3: Live Archive, inside this computer and Restore
                    // pick their disk on cards here.
                    View::Place if u.full_closed() && u.way.get() == Way::Full => return,
                    View::Place if u.stick_way().is_some() => {
                        u.show_view(View::Photos);
                        return;
                    }
                    View::Place if u.keep_running.get() && u.mode.get() == Mode::Setup => {
                        if let Some(f) = u.on_keep.borrow().as_ref() {
                            f();
                        }
                        return;
                    }
                    View::Place if u.keep_running.get() => {
                        u.show_view(View::Photos);
                        return;
                    }
                    View::Place => {
                        u.show_view(View::System);
                        return;
                    }
                    // Setup v3 (ADR 0034): the system disk is only picked
                    // here; the password and the photos come next, and
                    // everything is erased on the loading page.
                    View::System if u.mode.get() == Mode::Setup => {
                        let picked = u.choice.borrow().system.clone();
                        let hook = u.on_system_pick.borrow().clone();
                        if let (Some(sys), Some(f)) = (picked, hook) {
                            f(sys);
                        }
                        return;
                    }
                    View::Second => {
                        let two = u
                            .second_rows
                            .borrow()
                            .iter()
                            .find_map(|(n, _, c)| c.is_active().then(|| n.clone()));
                        let mut ch = u.choice.borrow_mut();
                        ch.data.truncate(1);
                        ch.all_space = false;
                        if let Some(n) = two {
                            ch.data.push(n);
                            ch.all_space = u.all_space.is_active();
                        }
                    }
                    View::Best => return,
                    View::System | View::Photos => {}
                }
                u.next.set_sensitive(false);
                u.choose_note.set_label("");
                let body = u.body();
                u.call(move |c| InstallMsg::Plan(c.post("live/install/plan", &body)));
            }
        }
    }

    /// A card's button: the answer
    /// to this question, then on at once (the demo has no Next here).
    fn card_picked(self: &Rc<Self>, disk: &str, action: &Value) {
        if let Some(way) = self.stick_way() {
            let pick = disk_cards::stick_pick(&self.disks.borrow(), way, disk, action);
            let Some(p) = pick else {
                self.choose_note.set_label(&text(
                    &self.texts,
                    "install.stick.changed",
                    "The disks changed. Choose again.",
                ));
                self.reload();
                return;
            };
            let other_kind = self.stick_kind.get().is_some_and(|k| k != p.reopen)
                || (p.reopen && self.stick_enc.get().is_some_and(|e| e != p.encrypted));
            if self.stick_after_pw.get() && other_kind {
                self.choose_note.set_label(&text(
                    &self.texts,
                    "install.stick.samekind",
                    "Your password is already saved for this kind of setup. Choose a disk of the same kind, or start the setup again.",
                ));
                return;
            }
            // Checked with a plan first: what the installer would do must
            // be this very pick (the card's delete included).
            self.choose_note.set_label("");
            self.next.set_sensitive(false);
            let body = disk_cards::stick_plan_body(&p);
            *self.pending_card.borrow_mut() = Some(p);
            self.call(move |c| InstallMsg::Plan(c.post("live/install/plan", &body)));
            return;
        }
        let Some(page) = self.card_page() else {
            return;
        };
        let Some(p) = disk_cards::picked(page, disk, action) else {
            return;
        };
        if let Some(sys) = p.system {
            self.pick_system(Some(sys));
            *self.system_delete.borrow_mut() = p.delete_os;
            self.choice.borrow_mut().delete_os = self.system_delete.borrow().clone();
            self.advance();
            return;
        }
        {
            let mut ch = self.choice.borrow_mut();
            ch.data = p.data.into_iter().collect();
            ch.reopen = p.reopen.into_iter().collect();
            ch.all_space = false;
            let kept = self.system_delete.borrow().clone();
            ch.delete_os = p
                .delete_os
                .or(kept.filter(|k| ch.system.as_deref() == Some(k.as_str())));
        }
        let first = self.choice.borrow().data.first().cloned();
        if page == Page::FullArchive
            && let Some(first) = first
        {
            let sys = self.choice.borrow().system.clone();
            if !disk_cards::second_disks(&self.disks.borrow(), &first, sys.as_deref()).is_empty() {
                self.show_view(View::Second);
                return;
            }
        }
        self.advance();
    }

    /// Which cards this question shows (`None`: not a disk question).
    fn card_page(&self) -> Option<Page> {
        match self.view.get() {
            View::System => Some(Page::FullSystem),
            // The stick's setup (0.3): its way's cards.
            View::Photos if self.stick_way().is_some() => self.stick_way().map(StickWay::page),
            // Restoring from the stick lists only old archives.
            View::Photos if self.keep_running.get() && self.way.get() == Way::Restore => {
                Some(Page::Restore)
            }
            // Keeping the stick (the Where page's pool, Settings): the
            // 0.2.9x list stays until the Live second disk is designed (it
            // can make a mirror of two disks; the cards pick one).
            View::Photos if self.keep_running.get() => None,
            View::Photos => Some(Page::FullArchive),
            View::Place | View::Second | View::Best => None,
        }
    }

    /// Draws the cards of this question, or "Add a second hard disk?".
    fn sync_cards(self: &Rc<Self>, v: View) {
        let page = self.card_page().filter(|_| self.cards_on.get());
        self.cards_group.set_visible(page.is_some());
        let system = self.choice.try_borrow().ok().and_then(|c| c.system.clone());
        if let Some(page) = page {
            let (_, title, lead) = crate::disk_page::DiskPage::heading(page);
            self.title.set_label(title);
            self.cards_group.set_description(Some(lead));
            let c = match self.stick_way() {
                Some(way) => disk_cards::stick_cards(&self.disks.borrow(), way),
                None => disk_cards::cards_for(&self.disks.borrow(), page, system.as_deref()),
            };
            self.cards.show_cards(c, page);
        }
        self.second_group.set_visible(v == View::Second);
        if v != View::Second {
            self.space_group.set_visible(false);
            return;
        }
        let t = &self.texts;
        let first = self
            .choice
            .try_borrow()
            .ok()
            .and_then(|c| c.data.first().cloned())
            .unwrap_or_default();
        let first_name = self
            .disks
            .borrow()
            .iter()
            .find(|d| d.name == first)
            .map(|d| {
                if d.model.is_empty() {
                    d.name.clone()
                } else {
                    d.model.clone()
                }
            })
            .unwrap_or_else(|| first.clone());
        self.title
            .set_label(&text(t, "install.two.title", "Add a second hard disk?"));
        self.second_group.set_description(Some(
            &text(
                t,
                "install.two.sub",
                "Your ALP-Archive can use two hard disks. Your first disk is {name}.",
            )
            .replace("{name}", &first_name),
        ));
        for (_, r, _) in self.second_rows.borrow_mut().drain(..) {
            self.second_group.remove(&r);
        }
        let list = disk_cards::second_disks(&self.disks.borrow(), &first, system.as_deref());
        for c in list {
            let row = adw::ActionRow::builder()
                .title(&c.title)
                .subtitle(format!("{} \u{b7} {}", c.kind, c.size))
                .build();
            let check = gtk4::CheckButton::new();
            row.add_prefix(&disk_icon(c.kind == "USB"));
            row.add_prefix(&check);
            row.set_activatable_widget(Some(&check));
            let (u, name) = (self.clone(), c.disk.clone());
            check.connect_toggled(move |b| {
                // One second disk at most; a second click takes it away.
                if b.is_active() {
                    for (n, _, other) in u.second_rows.borrow().iter() {
                        if *n != name {
                            other.set_active(false);
                        }
                    }
                }
                u.sync_second();
            });
            self.second_group.add(&row);
            self.second_rows.borrow_mut().push((c.disk, row, check));
        }
        // The second copy is the default each time (owner 2026-12-21).
        self.mirror.set_active(true);
        self.sync_second();
    }

    /// The two ways show once a second disk is picked; the button says
    /// what happens.
    fn sync_second(&self) {
        let picked = self
            .second_rows
            .borrow()
            .iter()
            .any(|(_, _, c)| c.is_active());
        self.space_group.set_visible(picked);
        style::set_button_text(
            &self.next,
            &if picked {
                text(&self.texts, "common.continue", "Continue")
            } else {
                text(&self.texts, "install.two.one", "Use one hard disk")
            },
        );
        self.next.set_sensitive(true);
    }

    /// "Find the best option for me": alpd's advice (`best`), the
    /// recommended way first; Choose ticks that way on the first page.
    /// Nothing is changed by looking.
    fn sync_best(self: &Rc<Self>) {
        for r in self.best_rows.borrow_mut().drain(..) {
            self.best_group.remove(&r);
        }
        let t = &self.texts;
        let b = self.best.borrow().clone();
        let deletes = |a: &Value| {
            a["main"]
                .as_array()
                .is_some_and(|m| m.iter().any(|c| !c["deletes"].is_null()))
        };
        let has_os = deletes(&b["advice"]);
        self.keep_os_row.set_visible(has_os);
        let a = if has_os && self.keep_os.is_active() {
            &b["keep_os"]
        } else {
            &b["advice"]
        };
        let mut list: Vec<Value> = a["main"].as_array().cloned().unwrap_or_default();
        if !a["small"].is_null() {
            list.push(a["small"].clone());
        }
        let name = |n: &Value| {
            let n = n.as_str().unwrap_or("");
            self.disks
                .borrow()
                .iter()
                .find(|d| d.name == n)
                .map(|d| {
                    if d.model.is_empty() {
                        d.name.clone()
                    } else {
                        d.model.clone()
                    }
                })
                .unwrap_or_else(|| n.to_string())
        };
        let mut rows = self.best_rows.borrow_mut();
        if list.is_empty() {
            let row = adw::ActionRow::builder()
                .title(text(
                    t,
                    "install.best.none",
                    "No disk for your archive was found. Plug in a hard disk, then press Refresh.",
                ))
                .title_lines(0)
                .build();
            self.best_group.add(&row);
            rows.push(row);
            return;
        }
        let mut shown = 0;
        for c in &list {
            let Some(way) = c["way"].as_str().and_then(Way::from_best) else {
                continue;
            };
            let i = shown;
            shown += 1;
            let title = match way {
                Way::Full => text(t, "install.way.full", "Install on this computer"),
                Way::Internal => text(
                    t,
                    "install.way.internal",
                    "Keep ALP-Archive inside this computer",
                ),
                _ => text(t, "install.way.live", "Run from the USB stick"),
            };
            let mut sub = text(t, "install.best.archive", "Your photos go on {disk}.")
                .replace("{disk}", &name(&c["archive"]));
            if !c["deletes"].is_null() {
                sub += " ";
                sub += &text(
                    t,
                    "install.best.deletes",
                    "Everything on {disk} is deleted.",
                )
                .replace("{disk}", &name(&c["deletes"]));
            }
            let row = adw::ActionRow::builder()
                .title(title)
                .subtitle(gtk4::glib::markup_escape_text(&sub).to_string())
                .subtitle_lines(0)
                .build();
            if i == 0 {
                row.add_suffix(&style::chip_label(
                    &text(t, "install.best.rec", "Recommended"),
                    "chip-ok",
                ));
            }
            let choose = gtk4::Button::builder()
                .label(text(t, "install.best.choose", "Choose"))
                .valign(gtk4::Align::Center)
                .css_classes(["pill", "suggested-action"])
                .build();
            let u = self.clone();
            choose.connect_clicked(move |_| {
                let check = match way {
                    Way::Full if u.full_closed() => None,
                    Way::Full => Some(u.place_install.clone()),
                    Way::Live => Some(u.place_keep.clone()),
                    w => u
                        .place_ways
                        .iter()
                        .find(|(x, _)| *x == w)
                        .map(|(_, c)| c.clone()),
                };
                if let Some(c) = check {
                    c.set_active(true);
                }
                u.show_view(View::Place);
            });
            row.add_suffix(&choose);
            self.best_group.add(&row);
            rows.push(row);
        }
    }

    /// The way picked on the first page.
    pub fn way(&self) -> Way {
        self.way.get()
    }

    /// The choice for alpd. Keeping the stick with new disks, it says
    /// whether they are inside the computer: from the way picked in setup
    /// (scenario C or Live; the installer refuses disks of the other kind),
    /// elsewhere from the disks themselves (mixed: not said, so refused).
    fn body(&self) -> Value {
        let c = self.choice.borrow();
        let mut v = c.json();
        if c.system.is_none() && !c.first_start && !c.data.is_empty() {
            let from_way = c.internal.or_else(|| {
                (self.mode.get() == Mode::Setup).then(|| self.way.get() == Way::Internal)
            });
            let disks = self.disks.borrow();
            let kinds: Vec<Option<bool>> = c
                .data
                .iter()
                .map(|n| disks.iter().find(|d| &d.name == n).and_then(|d| d.internal))
                .collect();
            if let Some(i) = keep_internal(from_way, &kinds) {
                v["internal"] = json!(i);
            }
        }
        v
    }

    /// A fresh answer for this question: the system disk of setup v3's
    /// photos page, and the Windows/macOS delete confirmed for it.
    fn fresh_choice(&self) -> Choice {
        let system = self.photos_system();
        let delete_os = self
            .system_delete
            .borrow()
            .clone()
            .filter(|d| system.as_deref() == Some(d.as_str()));
        Choice {
            first_start: self.mode.get() == Mode::FirstStart,
            system,
            delete_os,
            ..Choice::default()
        }
    }
}

impl InstallUi {
    fn wire_rest(
        self: &Rc<Self>,
        refresh: &gtk4::Button,
        place_install: &gtk4::CheckButton,
        place_keep: &gtk4::CheckButton,
        slide: &gtk4::Scale,
        go: &gtk4::Button,
        done: &gtk4::Button,
    ) {
        let ui = self;
        {
            let u = ui.clone();
            refresh.connect_clicked(move |_| u.reload());
            let u = ui.clone();
            place_install.connect_toggled(move |c| {
                if c.is_active() {
                    u.way.set(Way::Full);
                    u.keep_running.set(false);
                    u.sync_next();
                }
            });
            let ways = std::iter::once((Way::Live, place_keep.clone()))
                .chain(ui.place_ways.iter().cloned());
            for (way, check) in ways {
                let u = ui.clone();
                check.connect_toggled(move |c| {
                    if c.is_active() {
                        u.way.set(way);
                        for (_, r) in u.system_checks.borrow().iter() {
                            r.set_active(false);
                        }
                        u.pick_system(None);
                    }
                });
            }
            let u = ui.clone();
            ui.best_row
                .connect_activated(move |_| u.show_view(View::Best));
            let u = ui.clone();
            ui.keep_os.connect_active_notify(move |_| u.sync_best());
        }
        {
            // The slide only counts at the very end; letting go earlier
            // springs back.
            let u = ui.clone();
            slide.connect_value_changed(move |s| u.go.set_sensitive(s.value() >= 100.0));
        }
        {
            let u = ui.clone();
            go.connect_clicked(move |b| {
                // Before the setup's last question nothing is confirmed or
                // started here (setup.rs has the one delete page).
                if u.pre.get() {
                    return;
                }
                b.set_sensitive(false);
                u.confirm_note.set_label("");
                let mut body = u.body();
                body["confirm_erase"] = json!(*u.shown.borrow());
                body["confirm_token"] = json!(*u.token.borrow());
                u.call(move |c| InstallMsg::Started(c.post("live/install/start", &body)));
            });
        }
        {
            let u = ui.clone();
            done.connect_clicked(move |_| {
                // Finished: restart into the installed system. Failed: back
                // to a fresh disk list.
                if u.done.has_css_class("suggested-action") {
                    let _ = u.tx.send(Msg::PowerStart(true));
                } else {
                    u.load();
                }
            });
        }
    }

    fn call(&self, f: impl FnOnce(&Client) -> InstallMsg + Send + 'static) {
        let (c, tx) = (self.client.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Install(f(&c)));
        });
    }

    /// Opens the disk list from Settings > Advanced.
    pub fn open(self: &Rc<Self>) {
        self.mode.set(Mode::Settings);
        self.start(View::Place);
    }

    /// Opens the disk list as the setup's place step (Back: the Network step).
    pub fn open_setup(self: &Rc<Self>) {
        self.mode.set(Mode::Setup);
        self.start(View::Place);
    }

    /// After a restart between the saved password and the archive's place
    /// (the pick was only on this screen): "How do you want to set up
    /// ALP-OS and Archive?" again, without installing on a disk (that needs
    /// the password typed in this run); a card picked now is applied at
    /// once (coordinator, 2026-12-22, the recommended way).
    /// `locked`: the saved setup is encrypted; only a restore of the same
    /// kind is offered then (an encrypted old archive needs an encrypted
    /// index, a plain one the plain index), like after a password saved in
    /// this run.
    pub fn open_ways_after_password(self: &Rc<Self>, locked: bool) {
        self.mode.set(Mode::Setup);
        self.start(View::Place);
        self.place_install.set_sensitive(false);
        self.stick_after_pw.set(true);
        self.stick_enc.set(Some(locked));
        // Nothing comes before this page now: Back would only reopen it.
        self.cancel.set_visible(false);
    }

    /// Installing on a disk is not offered once the password was saved in
    /// an earlier run (it needs the password typed in this one).
    fn full_closed(&self) -> bool {
        self.stick_after_pw.get() && self.mode.get() == Mode::Setup
    }

    /// Opens the disk list for a protected pool from the Where page: the
    /// stick is kept, only archive disks are chosen (Back: the Where page).
    pub fn open_pool(self: &Rc<Self>) {
        self.mode.set(Mode::Pool);
        self.start(View::Photos);
    }

    /// The single list's answer (the first setup on the stick): erase this
    /// disk, or these two with the second copy (alpd makes them a mirror),
    /// and keep the photos on it. The person confirmed it on the "Ready
    /// to set up" page, after the encrypt question; this plans again (fresh
    /// confirm token) and starts at once when the plan erases exactly those
    /// disks with the contents confirmed. Anything else (a disk changed
    /// meanwhile) shows the install confirm page instead, with the slide.
    /// `delete_os`: the one disk's Windows or macOS was named and confirmed
    /// on the setup's delete page (alp-installer's `--delete-os`).
    pub fn erase_picked(
        self: &Rc<Self>,
        disks: &[Erasable],
        delete_os: bool,
        internal: Option<bool>,
    ) {
        self.card_erase.set(false);
        self.mode.set(Mode::Pool);
        self.pre.set(false);
        self.keep_running.set(true);
        let delete_os = match disks {
            [one] if delete_os => Some(one.disk.clone()),
            _ => None,
        };
        self.stick_kind.set(Some(false));
        *self.choice.borrow_mut() = Choice {
            data: disks.iter().map(|e| e.disk.clone()).collect(),
            delete_os,
            internal,
            ..Choice::default()
        };
        *self.pending_erase.borrow_mut() = Some(disks.to_vec());
        let body = self.body();
        self.call(move |c| InstallMsg::Plan(c.post("live/install/plan", &body)));
    }

    /// [`Self::erase_picked`] for a stick card's disk.
    pub fn erase_card(
        self: &Rc<Self>,
        disks: &[Erasable],
        delete_os: bool,
        internal: Option<bool>,
    ) {
        self.erase_picked(disks, delete_os, internal);
        self.card_erase.set(true);
    }

    /// Whether the erase that failed came from a stick card.
    pub fn erase_was_card(&self) -> bool {
        self.card_erase.get()
    }

    /// Another card, picked after the password was saved (the first disk
    /// could not be prepared): the setup's delete page is behind, so the
    /// plan is shown for confirming; nothing starts by itself.
    fn ask_erase(self: &Rc<Self>, p: &StickPick) {
        self.mode.set(Mode::Pool);
        self.pre.set(false);
        self.pending_erase.borrow_mut().take();
        self.card_erase.set(true);
        self.stick_kind.set(Some(false));
        *self.choice.borrow_mut() = Choice {
            data: vec![p.disk.disk.clone()],
            delete_os: p.delete_os.then(|| p.disk.disk.clone()),
            internal: Some(p.internal),
            ..Choice::default()
        };
        let body = self.body();
        self.call(move |c| InstallMsg::Plan(c.post("live/install/plan", &body)));
    }

    /// The restore picked on a stick card, after the password was sent:
    /// planned again, then started when the plan erases nothing and opens
    /// that disk ([`install::reopen_starts_unasked`]); else refused.
    pub fn reopen_picked(self: &Rc<Self>, disk: &str, encrypted: bool) {
        // Only stick cards reopen: a failure shows the cards again.
        self.card_erase.set(true);
        self.mode.set(Mode::Pool);
        self.pre.set(false);
        self.keep_running.set(true);
        *self.choice.borrow_mut() = Choice {
            reopen: vec![disk.to_string()],
            ..Choice::default()
        };
        *self.pending_reopen.borrow_mut() = Some(disk.to_string());
        self.stick_kind.set(Some(true));
        self.stick_enc.set(Some(encrypted));
        let body = self.body();
        self.call(move |c| InstallMsg::Plan(c.post("live/install/plan", &body)));
    }

    /// A stick card's pick, checked with its plan: on to the password (or,
    /// with the password saved, applied at once and planned again).
    fn stick_checked(self: &Rc<Self>, p: StickPick) {
        if self.stick_after_pw.get() {
            if p.reopen {
                self.reopen_picked(&p.disk.disk, p.encrypted);
            } else {
                self.ask_erase(&p);
            }
        } else if let Some(f) = self.on_stick_pick.borrow().as_ref() {
            f(p);
        }
    }

    /// The stick's way whose archive disk is picked on cards (0.3), when
    /// this is the stick's setup and alpd sent the disk rules.
    fn stick_way(&self) -> Option<StickWay> {
        if self.mode.get() != Mode::Setup || !self.keep_running.get() || !self.cards_on.get() {
            return None;
        }
        match self.way.get() {
            Way::Live => Some(StickWay::Live),
            Way::Internal => Some(StickWay::Internal),
            Way::Restore => Some(StickWay::Restore),
            Way::Full | Way::Portable => None,
        }
    }

    /// The stick's cards again, after the password was saved and the
    /// picked disk could not be prepared (`why`): another card applies at
    /// once.
    pub fn show_stick_failure(self: &Rc<Self>, why: &str) {
        self.mode.set(Mode::Setup);
        self.pre.set(false);
        self.sync_steps();
        self.keep_running.set(true);
        self.stick_after_pw.set(true);
        self.show_view(View::Photos);
        self.load();
        self.choose_note.set_label(why);
    }

    /// In the stick's setup, "Restore" and "Keep ALP-Archive inside this
    /// computer" exist only as cards: greyed until alpd's disk rules came
    /// (never the old folder list instead).
    fn sync_way_rows(&self) {
        let ready = self.cards_on.get() || self.mode.get() != Mode::Setup;
        for (w, c) in &self.place_ways {
            if !matches!(w, Way::Restore | Way::Internal) {
                continue;
            }
            if !ready {
                c.set_active(false);
            }
            if let Some(r) = c
                .ancestor(adw::ActionRow::static_type())
                .and_downcast::<adw::ActionRow>()
            {
                r.set_sensitive(ready);
            }
        }
    }

    /// The stick's cards again from the password page (Back), keeping the
    /// way chosen.
    pub fn back_to_stick_cards(self: &Rc<Self>) {
        self.mode.set(Mode::Setup);
        self.pre.set(false);
        self.sync_steps();
        self.keep_running.set(true);
        self.stick_after_pw.set(false);
        self.show_view(View::Photos);
        self.load();
    }

    /// The pending erase's plan came: start, or show it for confirming.
    fn start_confirmed(&self, disks: &[Erasable], p: &Plan) -> bool {
        if !install::plan_starts_unasked(p, disks) {
            return false;
        }
        *self.token.borrow_mut() = p.confirm_token.clone();
        *self.shown.borrow_mut() = disks.iter().map(|e| e.disk.clone()).collect();
        let mut body = self.body();
        body["confirm_erase"] = json!(*self.shown.borrow());
        body["confirm_token"] = json!(p.confirm_token);
        self.auto_start.set(true);
        self.call(move |c| InstallMsg::Started(c.post("live/install/start", &body)));
        true
    }

    /// First start of the installed system (ADR 0032): where the photos
    /// are kept. `pre`: the password is not sent yet, so the pages only
    /// ask (the answer goes to setup.rs); else Erase starts at once.
    pub fn open_first(self: &Rc<Self>, pre: bool) {
        self.mode.set(Mode::FirstStart);
        self.pre.set(pre);
        self.start(View::Photos);
    }

    /// Setup v3: back to "Which disk?" from the password page, keeping the
    /// disk picked.
    pub fn back_to_system(self: &Rc<Self>) {
        self.mode.set(Mode::Setup);
        self.pre.set(false);
        self.sync_steps();
        self.keep_running.set(false);
        self.place_install.set_active(true);
        self.show_view(View::System);
        self.load();
    }

    /// Setup v3: where the photos are kept, for an install on `system`
    /// (after the password). The pages only ask; the answer (with the
    /// plan's confirm token over every erased disk) goes to setup.rs.
    pub fn open_setup_photos(self: &Rc<Self>, system: String) {
        *self.setup_system.borrow_mut() = Some(system);
        self.mode.set(Mode::SetupPhotos);
        self.start(View::Photos);
        self.pre.set(true);
    }

    /// The setup's answer before its last question, with the plan made for
    /// it. Nothing is confirmed here: setup.rs names the disks again on the
    /// one delete page.
    fn first_picked(&self, p: &Plan) {
        let pick = DisksPick {
            choice: self.body(),
            erase: p.erasables(),
            token: p.confirm_token.clone(),
            room: self.room_words(p),
        };
        if let Some(f) = self.on_first_pick.borrow().as_ref() {
            f(Some(pick));
        }
    }

    /// After the password was sent: prepares the disks picked before it
    /// (the installer plans again and refuses if anything changed).
    pub fn start_first(&self, pick: &DisksPick) {
        self.mode.set(Mode::FirstStart);
        self.pre.set(false);
        let mut body = pick.choice.clone();
        body["confirm_erase"] = json!(pick.names());
        body["confirm_token"] = json!(pick.token);
        self.go.set_sensitive(false);
        self.call(move |c| InstallMsg::Started(c.post("live/install/start", &body)));
    }

    /// Setup v3's photos page: the system disk picked before (kept over a
    /// Refresh); `None` in every other mode.
    fn photos_system(&self) -> Option<String> {
        (self.mode.get() == Mode::SetupPhotos)
            .then(|| self.setup_system.borrow().clone())
            .flatten()
    }

    /// A fresh start of the questions at `view`.
    /// The step line on both pages: the place step on the stick's setup
    /// (step 4 of 9), the photos step at the installed first start (step
    /// 5 of 8, encryption not chosen yet); none from Settings or the
    /// Where page's pool list.
    fn sync_steps(&self) {
        let (n, of, key) = match self.mode.get() {
            Mode::Setup => (
                4,
                crate::setup::steps_total(true, false),
                "setup.name.place",
            ),
            Mode::FirstStart => (5, crate::setup::steps_total(false, false), "step.4"),
            // The photos' place in setup v3: the step after "Where should
            // ALPArchive run?" (0.2.89 order, before the password).
            Mode::SetupPhotos => (5, crate::setup::steps_total(true, false), "step.4"),
            Mode::Settings | Mode::Pool => (0, 0, ""),
        };
        for name in ["install", "install-confirm"] {
            let Some(p) = self.stack.child_by_name(name) else {
                continue;
            };
            if let Some(s) = style::find_class(&p, "steps") {
                s.set_visible(n > 0);
            }
            if n > 0 {
                let words = crate::setup::step_words(&self.texts, n, of, key);
                style::set_steps(&p, n, of, &words);
            }
        }
    }

    fn start(self: &Rc<Self>, view: View) {
        self.sync_steps();
        let t = &self.texts;
        let first = self.mode.get() == Mode::FirstStart;
        *self.choice.borrow_mut() = self.fresh_choice();
        if !first {
            self.pre.set(false);
        }
        self.progress_title.set_label(&if first {
            text(t, "install.progress.first", "Preparing your disks")
        } else {
            text(t, "install.progress.title", "Installing ALPArchive")
        });
        let pool = self.mode.get() == Mode::Pool;
        // Pool: the stick is kept; elsewhere nothing is picked yet.
        self.place_install.set_active(false);
        self.place_install.set_sensitive(true);
        self.place_keep.set_active(false);
        for (_, c) in &self.place_ways {
            c.set_active(false);
        }
        self.stick_after_pw.set(false);
        self.stick_kind.set(None);
        self.stick_enc.set(None);
        self.cards_on.set(false);
        self.sync_way_rows();
        self.way.set(Way::Full);
        self.keep_running.set(pool);
        self.show_view(view);
        self.load();
    }

    /// Shows one question of the choose page.
    fn show_view(self: &Rc<Self>, v: View) {
        let t = &self.texts;
        self.view.set(v);
        // Another question starts at its top, not where the last one was
        // scrolled to.
        self.choose.scroll_to_top();
        self.title.set_label(&match v {
            View::Place => text(
                t,
                "install.how.title",
                "How do you want to set up ALP-OS and Archive?",
            ),
            View::Best => text(t, "install.best", "Find the best option for me"),
            View::System => text(
                t,
                "install.system.title2",
                "Which disk should ALPArchive go on?",
            ),
            View::Photos => text(
                t,
                "install.photos.title",
                "Where should your photos be kept?",
            ),
            View::Second => text(t, "install.two.title", "Add a second hard disk?"),
        });
        self.place_group.set_visible(v == View::Place);
        self.best_group.set_visible(v == View::Best);
        self.system_group.set_visible(v == View::System);
        self.data_group.set_visible(v == View::Photos);
        let old = !self.reopen_checks.borrow().is_empty();
        self.reopen_group
            .set_visible(v == View::Photos && old && !self.keep_running.get());
        self.on_system.root.set_visible(false);
        self.refresh.set_visible(v != View::Place);
        // The first start's page goes back to the password only before it
        // is sent; there is nothing before it afterwards.
        // The ways page after a restart (password saved earlier) has
        // nothing before it either: Back would only reopen it.
        self.cancel.set_visible(
            (self.mode.get() != Mode::FirstStart || self.pre.get())
                && !(v == View::Place && self.full_closed()),
        );
        // The first page of the setup goes back to Network; from Settings
        // it is Cancel; later pages go one question back.
        let first = v == View::Place || self.mode.get() == Mode::Pool;
        style::set_button_text(
            &self.cancel,
            &if first && self.mode.get() == Mode::Settings {
                text(t, "common.cancel", "Cancel")
            } else {
                text(t, "common.back", "Back")
            },
        );
        self.choose_note.set_label("");
        // 0.3 cards replace the lists when alpd sent the disk rules.
        let cards = self.cards_on.get() && self.card_page().is_some();
        if cards || v == View::Second {
            self.system_group.set_visible(false);
            self.data_group.set_visible(false);
            self.reopen_group.set_visible(false);
        }
        // Photos on their own disk are a card's button; without one, this
        // button keeps them with ALP-OS and says so.
        let same_disk = cards && v == View::Photos && self.mode.get() == Mode::SetupPhotos;
        style::set_button_text(
            &self.next,
            &if same_disk {
                self.texts.t("install.same_disk")
            } else {
                text(t, "common.continue", "Continue")
            },
        );
        if same_disk {
            self.next.remove_css_class("suggested-action");
        } else {
            self.next.add_css_class("suggested-action");
        }
        // A card page starts with no disk picked (Back from "Add a second
        // hard disk?" or a Refresh must not keep a hidden answer): only
        // the system disk and its confirmed delete stay.
        if cards
            && v == View::Photos
            && let Ok(mut ch) = self.choice.try_borrow_mut()
        {
            ch.data.clear();
            ch.reopen.clear();
            ch.all_space = false;
            let kept = self.system_delete.borrow().clone();
            ch.delete_os = kept.filter(|k| ch.system.as_deref() == Some(k.as_str()));
        }
        self.sync_cards(v);
        if v == View::Best {
            self.sync_best();
        }
        self.sync_rows();
        self.sync_next();
    }

    /// Next is ready when this page's question has an answer.
    fn sync_next(&self) {
        let Ok(ch) = self.choice.try_borrow() else {
            return;
        };
        let ok = match self.view.get() {
            View::Place => {
                self.place_install.is_active()
                    || self.place_keep.is_active()
                    || self.place_ways.iter().any(|(_, c)| c.is_active())
            }
            View::Best => false,
            View::System => ch.system.is_some(),
            // First start, or installing (setup v3): none ticked keeps the
            // photos on the system disk.
            View::Photos if ch.first_start || self.mode.get() == Mode::SetupPhotos => true,
            // Keeping the stick needs a disk for the photos (the installer
            // refuses without one).
            View::Photos => !self.keep_running.get() || !ch.data.is_empty(),
            // "Use one hard disk" or Continue: always an answer.
            View::Second => true,
        };
        // Step 1 with cards: a card's button is the answer (no Next, as in
        // the demo).
        let cards_system = self.cards_on.get()
            && (self.view.get() == View::System
                || (self.view.get() == View::Photos && self.stick_way().is_some()));
        self.next
            .set_visible(!cards_system && self.view.get() != View::Best);
        self.next.set_sensitive(ok);
    }

    /// The disk list, fresh from alpd (the mode stays).
    fn load(self: &Rc<Self>) {
        self.choose_note.set_label("");
        self.next.set_sensitive(false);
        self.stack.set_visible_child_name("install");
        self.call(|c| InstallMsg::Disks(c.get("live/install/disks")));
    }

    /// Refresh: the list again, keeping what is still there and ticked.
    fn reload(self: &Rc<Self>) {
        self.refresh.set_sensitive(false);
        self.load();
    }

    pub fn handle(self: &Rc<Self>, m: InstallMsg) {
        let err = |e: ApiError| self.texts.err(&e.key, &e.message);
        match m {
            InstallMsg::Disks(Ok(w)) => {
                *self.best.borrow_mut() = w["best"].clone();
                self.show_disks(&install::disks(&w));
            }
            // Still offer "Keep running from this USB stick" when the list
            // cannot be read (laptop report 0.2.81: an empty page).
            InstallMsg::Disks(Err(e)) => {
                self.show_disks(&[]);
                self.choose_note.set_label(&err(e));
            }
            InstallMsg::Plan(Ok(w)) if self.pending_card.borrow().is_some() => {
                let p = install::plan(&w);
                let Some(card) = self.pending_card.borrow_mut().take() else {
                    return;
                };
                match disk_cards::stick_plan_check(&card, &p) {
                    Some(ok) => self.stick_checked(ok),
                    None => {
                        self.choose_note.set_label(&text(
                            &self.texts,
                            "install.stick.changed",
                            "The disks changed. Choose again.",
                        ));
                        self.reload();
                    }
                }
            }
            InstallMsg::Plan(Err(e)) if self.pending_card.borrow().is_some() => {
                self.pending_card.borrow_mut().take();
                self.sync_next();
                self.choose_note.set_label(&err(e));
            }
            InstallMsg::Plan(Ok(w)) if self.pending_reopen.borrow().is_some() => {
                let p = install::plan(&w);
                let disk = self.pending_reopen.borrow_mut().take().unwrap_or_default();
                if install::reopen_starts_unasked(&p, &disk) {
                    *self.token.borrow_mut() = p.confirm_token.clone();
                    self.shown.borrow_mut().clear();
                    let mut body = self.body();
                    body["confirm_erase"] = json!([]);
                    body["confirm_token"] = json!(p.confirm_token);
                    self.auto_start.set(true);
                    self.call(move |c| InstallMsg::Started(c.post("live/install/start", &body)));
                } else {
                    self.erase_failed(text(
                        &self.texts,
                        "install.reopen.changed",
                        "The disks changed. Choose the disk with your ALP-Archive again.",
                    ));
                }
            }
            InstallMsg::Plan(Ok(w)) => {
                let p = install::plan(&w);
                let pending = self.pending_erase.borrow_mut().take();
                match pending {
                    Some(e) if self.start_confirmed(&e, &p) => {}
                    Some(_) => {
                        // A stick card's disk: Back leads to its cards.
                        if self.cards_on.get()
                            && matches!(self.way.get(), Way::Live | Way::Internal | Way::Restore)
                        {
                            self.stick_after_pw.set(true);
                        }
                        // Not what was confirmed (a disk changed, or two
                        // disks would not be a mirror): the person decides
                        // on the install confirm page; the setup stops
                        // waiting. Its Back leads to the Where page in its
                        // after-password form (where_page `back_here`).
                        let hook = self.on_erase_started.borrow_mut().take();
                        if let Some(f) = &hook {
                            f();
                        }
                        *self.on_erase_started.borrow_mut() = hook;
                        self.show_plan(&p);
                    }
                    None => self.show_plan(&p),
                }
            }
            InstallMsg::Plan(Err(e)) => {
                let reopen = self.pending_reopen.borrow_mut().take().is_some();
                if self.pending_erase.borrow_mut().take().is_some() || reopen {
                    self.erase_failed(err(e));
                    return;
                }
                self.sync_next();
                self.choose_note.set_label(&err(e));
            }
            InstallMsg::Started(Ok(_)) => {
                if self.auto_start.replace(false)
                    && let Some(f) = self.on_erase_started.borrow().as_ref()
                {
                    f();
                }
                self.bar.set_fraction(0.0);
                self.done.set_visible(false);
                self.stack.set_visible_child_name("install-progress");
            }
            InstallMsg::Started(Err(e)) if self.auto_start.replace(false) => {
                self.erase_failed(err(e));
            }
            InstallMsg::Started(Err(e)) => {
                self.go.set_sensitive(true);
                self.confirm_note.set_label(&err(e));
            }
        }
    }

    fn erase_failed(&self, why: String) {
        // Take the hook out while it runs (it may touch this page), then put it back.
        let hook = self.on_erase_failed.take();
        if let Some(f) = &hook {
            f(why);
        }
        if self.on_erase_failed.borrow().is_none() {
            *self.on_erase_failed.borrow_mut() = hook;
        }
    }

    fn show_disks(self: &Rc<Self>, disks: &[Disk]) {
        for r in self.rows.borrow_mut().drain(..) {
            if let Some(g) = r
                .parent()
                .and_then(|p| p.ancestor(adw::PreferencesGroup::static_type()))
            {
                g.downcast::<adw::PreferencesGroup>().unwrap().remove(&r);
            }
        }
        self.refresh.set_sensitive(true);
        // Kept over a Refresh: what is still listed and still ticked.
        // The disks are picked again; which question this is stays (the
        // first start must never turn into a keep-running plan).
        let prev = std::mem::replace(&mut *self.choice.borrow_mut(), self.fresh_choice());
        self.data_checks.borrow_mut().clear();
        self.reopen_checks.borrow_mut().clear();
        self.system_checks.borrow_mut().clear();
        *self.disks.borrow_mut() = disks.to_vec();
        self.cards_on.set(disks.iter().any(|d| !d.offers.is_null()));
        self.sync_way_rows();
        let t = &self.texts;
        let mut rows = self.rows.borrow_mut();
        // A hidden button anchors the group: the disks look round (one
        // choice), and the choice can be cleared.
        let first: Option<gtk4::CheckButton> = Some(gtk4::CheckButton::new());
        // Kept alive with the rows (a nameless entry never matches a disk).
        if let Some(a) = &first {
            self.system_checks
                .borrow_mut()
                .push((String::new(), a.clone()));
        }
        // "512 GB · has Windows on it" (UX review 0.2.86, P1 setup 2).
        let subtitle = |d: &Disk| {
            let (kind, label) = install::plain_contents(&d.contents);
            let words = match kind {
                "empty" => text(t, "disk.has.empty", "empty"),
                "windows" => text(t, "disk.has.windows", "has Windows on it"),
                "bitlocker" => text(t, "disk.has.bitlocker", "locked with BitLocker"),
                "linux" => text(t, "disk.has.linux", "has Linux files on it"),
                "mac" => text(t, "disk.has.mac", "has Mac files on it"),
                "alp_install" => text(
                    t,
                    "disk.has.alp_install",
                    "has an unfinished ALPArchive install",
                ),
                _ => text(t, "disk.has.files", "has files on it"),
            };
            let s = match label {
                Some(l) => format!("{} · {words} (\u{201c}{l}\u{201d})", d.size),
                None => format!("{} · {words}", d.size),
            };
            gtk4::glib::markup_escape_text(&s).to_string()
        };
        let title = |d: &Disk| {
            if d.model.is_empty() {
                d.name.clone()
            } else {
                d.model.clone()
            }
        };
        // Badge first: prefixes are shown in the reverse order of adding,
        // so the badge sits next to the name.
        let badge = |row: &adw::ActionRow, d: &Disk| {
            if let Some(b) = kind_badge(t, &d.kind) {
                row.add_prefix(&b);
            }
        };

        // Where the system lives: one choice among the disks that can hold
        // it, or keep running from the stick.
        let radio = |row: &adw::ActionRow, group: &Option<gtk4::CheckButton>| {
            let c = gtk4::CheckButton::new();
            if let Some(g) = group {
                c.set_group(Some(g));
            }
            row.add_prefix(&c);
            row.set_activatable_widget(Some(&c));
            c
        };
        // Old archives are listed in their own group, not greyed out here.
        for d in disks.iter().filter(|d| !d.reopenable) {
            let row = adw::ActionRow::builder()
                .title(title(d))
                .subtitle(match &d.reason {
                    Some((key, en)) => gtk4::glib::markup_escape_text(&format!(
                        "{} · {}",
                        d.size,
                        text(t, &format!("install.reason.{key}"), en)
                    ))
                    .to_string(),
                    None => subtitle(d),
                })
                .build();
            badge(&row, d);
            row.add_prefix(&disk_icon(d.usb));
            if d.can_be_system {
                let c = radio(&row, &first);
                self.system_checks
                    .borrow_mut()
                    .push((d.name.clone(), c.clone()));
                let (u, name) = (self.clone(), d.name.clone());
                c.connect_toggled(move |c| {
                    if c.is_active() {
                        u.pick_system(Some(name.clone()));
                    }
                });
            } else {
                // An empty place where the round button would be, so the
                // icons of every row line up.
                let gap = gtk4::CheckButton::new();
                gap.set_opacity(0.0);
                gap.set_can_target(false);
                gap.set_focusable(false);
                row.add_prefix(&gap);
                row.set_sensitive(false);
            }
            self.system_group.add(&row);
            rows.push(row);
        }
        // No disk at all: say so, and that a missing driver may be why
        // (owner, 2026-11-26: tell the person when the computer is not
        // supported, instead of an empty list).
        if disks.is_empty() {
            self.choose_note.set_label(&text(
                t,
                "install.no_disks",
                "No disks were found in this computer, and ALPArchive needs one for your photos. Plug in a USB disk, then press Refresh. If this computer has a disk inside, ALPArchive may not support it yet.",
            ));
        }

        // Old archives: open again with the recovery words, or leave alone.
        let old: Vec<&Disk> = disks.iter().filter(|d| d.reopenable).collect();
        for d in old {
            let row = adw::ActionRow::builder()
                .title(title(d))
                .subtitle(format!(
                    "{} · {}",
                    d.size,
                    text(
                        t,
                        "install.reopen.row",
                        "An ALPArchive archive from before: can be opened again"
                    )
                ))
                .build();
            // A clear button, not a tick box (UX gate 0.2.89 pass 5).
            let c = gtk4::ToggleButton::builder()
                .label(text(t, "install.reopen.open", "Open this archive"))
                .valign(gtk4::Align::Center)
                .css_classes(["pill"])
                .build();
            badge(&row, d);
            row.add_prefix(&style::chip("drive-harddisk-symbolic", Tone::Ok, 20));
            row.add_suffix(&c);
            row.set_activatable_widget(Some(&c));
            let (u, name) = (self.clone(), d.name.clone());
            c.connect_toggled(move |c| {
                {
                    let mut ch = u.choice.borrow_mut();
                    ch.reopen.retain(|n| *n != name);
                    if c.is_active() {
                        ch.reopen.push(name.clone());
                    }
                }
                u.sync_rows();
                u.sync_next();
            });
            self.reopen_group.add(&row);
            self.reopen_checks.borrow_mut().push((row.clone(), c));
            rows.push(row);
        }

        // Archive disks: any number of the usable ones.
        for d in disks.iter().filter(|d| d.can_be_data) {
            let mut sub = subtitle(d);
            if d.small {
                sub += "\n";
                sub += &text(
                    t,
                    "install.small",
                    "Small disk: room for only about 2,000 photos or a few videos. It will be full soon; use a bigger disk for your real archive.",
                );
            }
            let row = adw::ActionRow::builder()
                .title(title(d))
                .subtitle(sub)
                .build();
            if let Some(a) = advice(t, &d.kind) {
                row.add_suffix(&a);
            }
            let c = gtk4::CheckButton::new();
            badge(&row, d);
            row.add_prefix(&disk_icon(d.usb));
            row.add_prefix(&c);
            row.set_activatable_widget(Some(&c));
            let (u, name) = (self.clone(), d.name.clone());
            c.connect_toggled(move |c| {
                {
                    let mut ch = u.choice.borrow_mut();
                    ch.data.retain(|n| *n != name);
                    if c.is_active() {
                        ch.data.push(name.clone());
                    }
                }
                u.sync_rows();
                u.sync_next();
            });
            self.data_group.add(&row);
            self.data_checks
                .borrow_mut()
                .push((d.name.clone(), row.clone(), c));
            rows.push(row);
        }
        drop(rows);
        // Tick again what was ticked before a Refresh.
        if let Some(sys) = &prev.system {
            for (n, c) in self.system_checks.borrow().iter() {
                if n == sys {
                    c.set_active(true);
                }
            }
        }
        // Card pages show no tick: nothing hidden is ticked again.
        let cards = self.cards_on.get();
        for (n, _, c) in self.data_checks.borrow().iter() {
            if !cards && prev.data.contains(n) {
                c.set_active(true);
            }
        }
        if self.keep_running.get() {
            self.choice.borrow_mut().system = None;
        }
        self.show_view(self.view.get());
    }

    fn pick_system(&self, system: Option<String>) {
        // The system disk already holds the archive when no other disk is
        // chosen; it cannot also be a separate archive disk.
        for (name, _, check) in self.data_checks.borrow().iter() {
            if system.as_deref() == Some(name.as_str()) {
                check.set_active(false);
            }
        }
        // Keep running from the stick: nothing is installed, so no old
        // archive is opened by this install.
        if system.is_none() {
            for (_, check) in self.reopen_checks.borrow().iter() {
                check.set_active(false);
            }
        }
        if system.is_none() {
            self.keep_running
                .set(self.way.get() != Way::Full || self.mode.get() == Mode::Pool);
        }
        self.choice.borrow_mut().system = system;
        self.sync_rows();
        self.sync_next();
    }

    /// Which rows can be ticked now: an old archive opened again and new
    /// archive disks do not mix; the system disk is never an archive disk.
    fn sync_rows(&self) {
        let Ok(ch) = self.choice.try_borrow() else {
            return;
        };
        let (reopening, new_data) = (!ch.reopen.is_empty(), !ch.data.is_empty());
        for (name, row, _) in self.data_checks.borrow().iter() {
            // The disk ALPArchive goes on is not offered again here.
            let system = ch.system.as_deref() == Some(name.as_str());
            row.set_visible(!system);
            row.set_sensitive(!reopening && !system);
        }
        for (row, _) in self.reopen_checks.borrow().iter() {
            row.set_sensitive(!new_data && !self.keep_running.get());
        }
        // No archive disk ticked: the archive is kept on the system disk.
        let system_kind = ch.system.as_deref().and_then(|n| {
            self.disks
                .borrow()
                .iter()
                .find(|d| d.name == n)
                .map(|d| d.kind.clone())
        });
        let why = match system_kind.as_deref() {
            Some(k) if !new_data && !reopening => kind_advice(&self.texts, k),
            _ => None,
        };
        if self.view.get() != View::Photos {
            self.on_system.set("");
            return;
        }
        // Keeping the stick needs a disk for the archive (the installer
        // refuses without one): say so before Next, not after.
        // The "?" only where there is a reason to explain (below).
        self.on_system_help.button.set_visible(why.is_some());
        if ch.first_start {
            if !new_data && !reopening {
                self.on_system.say(
                    "",
                    &text(
                        &self.texts,
                        "install.first.this_disk",
                        "No disk ticked: your photos are kept on the disk ALPArchive runs from.",
                    ),
                );
            } else {
                self.on_system.set("");
            }
            return;
        }
        // A stick way's cards say all this themselves.
        if self.stick_way().is_some() {
            self.on_system.set("");
            return;
        }
        if self.keep_running.get() && !new_data {
            let none = self.data_checks.borrow().is_empty();
            self.on_system.say(
                "",
                &if none {
                    text(
                        &self.texts,
                        "install.keep.no_disk",
                        "To keep running from this USB stick, ALPArchive needs a second disk for your photos. Plug in a USB disk, then press Refresh.",
                    )
                } else {
                    text(
                        &self.texts,
                        "install.keep.pick2",
                        "Tick a disk for your photos.",
                    )
                },
            );
            return;
        }
        // The cards are the answer; the button below them is the other one
        // (say it plainly, never as a warning that moves the page).
        if self.cards_on.get() && self.mode.get() == Mode::SetupPhotos {
            self.on_system
                .say("", &self.texts.t("install.same_disk.note"));
            if let Some(why) = why {
                self.on_system_help.set(&why, &why);
            }
            return;
        }
        match why {
            Some(why) => {
                let short = text(
                    &self.texts,
                    "install.on_system",
                    "Your photos will be kept on the system disk.",
                );
                self.on_system.say("warn", &short);
                self.on_system_help.set(&why, &format!("{short} {why}"));
            }
            None => self.on_system.set(""),
        }
    }

    /// "3.6 TB" and, on its own line, what happens when a disk breaks.
    fn room_words(&self, p: &Plan) -> String {
        if p.archive_later {
            return String::new();
        }
        let t = &self.texts;
        let protection = match p.protection.as_str() {
            "disk_failure" => text(
                t,
                "install.prot.two",
                "Every photo is kept on two disks: one disk can fail.",
            ),
            "bit_rot_only" => text(
                t,
                "install.prot.one",
                "One disk: damaged files are repaired, but a broken disk loses the archive. Keep a backup.",
            ),
            _ => text(
                t,
                "install.prot.none",
                "No protection against a broken disk. Keep a backup.",
            ),
        };
        format!("{}\n{protection}", p.usable)
    }

    fn show_plan(&self, p: &Plan) {
        let t = &self.texts;
        *self.token.borrow_mut() = p.confirm_token.clone();
        // The setup's last question is still to come: the answer goes back
        // to it, and nothing is confirmed or erased here.
        if self.pre.get() {
            self.shown.borrow_mut().clear();
            self.sync_next();
            self.first_picked(p);
            return;
        }
        // First start with nothing erased (this disk, or an old archive):
        // no erase to confirm.
        if self.mode.get() == Mode::FirstStart && p.erases.is_empty() {
            self.shown.borrow_mut().clear();
            self.start_first(&DisksPick {
                choice: self.body(),
                erase: Vec::new(),
                token: p.confirm_token.clone(),
                room: String::new(),
            });
            return;
        }
        for r in self.erase_rows.borrow_mut().drain(..) {
            if let Some(g) = r
                .parent()
                .and_then(|p| p.ancestor(adw::PreferencesGroup::static_type()))
            {
                g.downcast::<adw::PreferencesGroup>().unwrap().remove(&r);
            }
        }
        let mut rows = self.erase_rows.borrow_mut();
        for (name, model, size, contents) in &p.erases {
            let what = if contents.is_empty() {
                text(t, "install.blank", "Blank")
            } else {
                contents.join(", ")
            };
            let row = adw::ActionRow::builder()
                .title(format!(
                    "{} · {size}",
                    if model.is_empty() { name } else { model }
                ))
                .subtitle(what)
                .build();
            if contents.is_empty() {
                row.add_prefix(&style::chip("drive-harddisk-symbolic", Tone::Teal, 20));
            } else {
                row.add_css_class("danger-row");
                row.add_prefix(&style::chip("dialog-warning-symbolic", Tone::Bad, 20));
            }
            self.erase_group.add(&row);
            rows.push(row);
        }
        for name in &p.reopen {
            let shown = self.disks.borrow();
            let title = match shown.iter().find(|d| d.name == *name) {
                Some(d) if !d.model.is_empty() => format!("{} · {}", d.model, d.size),
                _ => name.clone(),
            };
            let row = adw::ActionRow::builder()
                .title(title)
                .subtitle(text(
                    t,
                    "install.kept.row",
                    "Opened with your recovery words after the restart",
                ))
                .build();
            row.add_prefix(&style::chip("drive-harddisk-symbolic", Tone::Ok, 20));
            self.kept_group.add(&row);
            rows.push(row);
        }
        self.kept_group.set_visible(!p.reopen.is_empty());
        *self.shown.borrow_mut() = p.erases.iter().map(|e| e.0.clone()).collect();
        self.summary.set_label(&if p.archive_later {
            text(
                t,
                "install.later",
                "After the restart you choose where your photos are kept: on this disk or on other disks.",
            )
        } else {
            format!(
                "{}: {}",
                text(t, "install.space", "Space for photos"),
                self.room_words(p)
            )
        });
        // Files on a disk: the strong warning and the slide. Blank disks:
        // the button alone.
        let strong = p.strong_warning;
        self.warning.root.set_visible(strong);
        self.slide.set_visible(strong);
        self.slide_hint.set_visible(strong);
        self.slide.set_value(0.0);
        self.go.set_sensitive(!strong);
        self.confirm_note.set_label("");
        self.sync_next();
        // Keeping the stick installs nothing: the button says what it does.
        style::set_button_text(
            &self.go,
            &if self.choice.borrow().system.is_none() {
                text(t, "install.go.keep", "Erase and make the archive")
            } else {
                text(t, "install.go", "Erase and install")
            },
        );
        self.stack.set_visible_child_name("install-confirm");
    }

    /// Progress from `state.install` (polled with the rest of the state).
    pub fn show_job(&self, job: &Option<Job>) {
        let Some(j) = job else { return };
        // Setup v3: an install started by the setup shows on its loading
        // page (setup.rs), never here.
        if self.mode.get() == Mode::SetupPhotos {
            return;
        }
        if self.stack.visible_child_name().as_deref() != Some("install-progress") {
            if !j.running {
                return;
            }
            // An install already running (the screen restarted).
            self.stack.set_visible_child_name("install-progress");
        }
        let t = &self.texts;
        self.bar.set_fraction(f64::from(j.percent) / 100.0);
        match j.result.as_deref() {
            None => {
                self.step.set_label(&text(t, &j.key, &j.message));
                self.done.set_visible(false);
            }
            // Kept on the stick (the pool): the setup's pool page follows
            // by itself; nothing to restart.
            Some("ok") if self.choice.borrow().system.is_none() => {
                self.done.set_visible(false);
            }
            Some("ok") => {
                self.step.set_label(&text(
                    t,
                    "install.done",
                    "ALPArchive is installed. Remove the USB stick, then restart.",
                ));
                self.done
                    .set_label(&text(t, "power.restart.yes", "Restart now"));
                self.done.add_css_class("suggested-action");
                self.done.set_visible(true);
            }
            Some(code) => {
                self.step.set_label(&format!(
                    "{} {} ({code})",
                    text(t, "install.failed", "The install stopped."),
                    j.detail
                ));
                self.done.set_label(&text(t, "common.back", "Back"));
                self.done.remove_css_class("suggested-action");
                self.done.set_visible(true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeping_the_stick_says_where_the_disks_are() {
        // The setup's way wins (the installer checks the disks against it).
        assert_eq!(keep_internal(Some(false), &[Some(true)]), Some(false));
        assert_eq!(keep_internal(Some(true), &[Some(false)]), Some(true));
        // Elsewhere: the disks, when they agree.
        assert_eq!(keep_internal(None, &[Some(true), Some(true)]), Some(true));
        assert_eq!(keep_internal(None, &[Some(false)]), Some(false));
        assert_eq!(keep_internal(None, &[Some(true), Some(false)]), None);
        assert_eq!(keep_internal(None, &[None]), None);
        assert_eq!(keep_internal(None, &[]), None);
    }

    #[test]
    fn choice_to_alpd() {
        // Installing: the system disk and the photos disks, all chosen
        // before installing (setup v3, ADR 0034).
        let c = Choice {
            system: Some("sda".into()),
            data: vec!["sdb".into()],
            ..Choice::default()
        };
        assert_eq!(c.json(), json!({"system": "sda", "data": ["sdb"]}));
        // First start: the photos disks only.
        let c = Choice {
            data: vec!["sdb".into()],
            first_start: true,
            ..Choice::default()
        };
        assert_eq!(c.json(), json!({"first_start": true, "data": ["sdb"]}));
        let c = Choice {
            reopen: vec!["sdc".into()],
            first_start: true,
            ..Choice::default()
        };
        assert_eq!(
            c.json(),
            json!({"first_start": true, "data": [], "reopen": ["sdc"]})
        );
        let c = Choice {
            system: Some("sda".into()),
            reopen: vec!["sdb".into(), "sdc".into()],
            ..Choice::default()
        };
        assert_eq!(
            c.json(),
            json!({"system": "sda", "data": [], "reopen": ["sdb", "sdc"]})
        );
        let c = Choice::default();
        assert_eq!(c.json()["keep_running"], true);
    }

    #[test]
    fn delete_os_and_all_space_reach_alpd() {
        // "Delete Windows and install ALP-OS", confirmed in the wizard.
        let c = Choice {
            system: Some("nvme0n1".into()),
            delete_os: Some("nvme0n1".into()),
            ..Choice::default()
        };
        assert_eq!(
            c.json(),
            json!({"system": "nvme0n1", "data": [], "delete_os": "nvme0n1"})
        );
        // Two disks: the second copy unless "Use all the space".
        let mut c = Choice {
            system: Some("nvme0n1".into()),
            data: vec!["sda".into(), "sdb".into()],
            ..Choice::default()
        };
        assert!(c.json().get("space").is_none());
        c.all_space = true;
        assert_eq!(c.json()["space"], "all");
        // Never with one disk.
        c.data.pop();
        assert!(c.json().get("space").is_none());
    }
}
