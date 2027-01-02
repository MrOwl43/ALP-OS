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
//!   ([`crate::disk_page`]) instead of the 0.2.9x lists; a red button runs
//!   the delete wizard (popup, STOP!, LAST CHANCE!) before anything is
//!   picked. A full install with another empty disk inside then asks
//!   "Add a second hard disk?" (second copy by default, or all the space).

mod scenario;
mod second;
mod way_tiles;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc;

use alp_screen::api::{ApiError, Client};
use alp_screen::disk_cards::{self, Page, StickPick, StickWay};
use alp_screen::i18n::Texts;
use alp_screen::model::install::{self, Disk, Job, Plan};
use alp_screen::model::place::Erasable;
use alp_screen::pictures::{
    Picture,
    Plan::{Installed, Shared, Stick},
};
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use scenario::Scenario;
use serde_json::{Value, json};

use crate::Msg;
use crate::setup::milestones::Milestones;
use crate::style::motion::{self, On, Stage};
use crate::style::{self, Tone};

pub enum InstallMsg {
    Disks(u64, Result<Value, ApiError>),
    Plan(u64, Result<Value, ApiError>),
    Started(Result<Value, ApiError>),
    /// `archive/test-old` said which disks an old archive is on.
    Old(u64, Result<Value, ApiError>),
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
    /// The disks whose Windows or macOS the person confirmed deleting in
    /// the delete wizard (0.3; alp-installer refuses any other disk).
    delete_os: Vec<String>,
    /// The disks whose old ALP-Archive was confirmed for destroying there.
    destroy: Vec<String>,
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
        // Only with the disks they were confirmed for.
        for (key, disks) in [
            ("delete_os", &self.delete_os),
            ("destroy_archive", &self.destroy),
        ] {
            let used: Vec<&String> = disks
                .iter()
                .filter(|d| self.system.as_ref() == Some(*d) || self.data.contains(d))
                .collect();
            if !used.is_empty() {
                v[key] = json!(used);
            }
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
    /// "Find the best option" (demo 0.28): the disks we found.
    Found,
    /// Then alp-installer's advice (S5).
    Best,
    /// How it works with the disk just chosen (demo 0.28 `scen`).
    Scenario,
}

/// What Continue does on [`View::Scenario`]: the answer given before it.
#[derive(Clone)]
enum After {
    Stick(Box<StickPick>),
    First,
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
    /// The disks the confirm page showed as erased.
    pub erase: Vec<String>,
    /// The plan's `confirm_token`.
    pub token: String,
    /// A disk to erase holds files: the "Ready to set up" page asks for
    /// the slide (the only confirm, UX strategy 0.2.89).
    pub holds_files: bool,
    /// Every delete in the plan was confirmed on the disk pages (STOP! and
    /// LAST CHANCE!): the summary only names it, as in demo 0.28.
    pub agreed: bool,
    /// The disks' own names for the summary ("Toshiba Canvio, 1 TB"): the
    /// ALP-OS disk (empty: none) and the archive's.
    pub system_name: String,
    pub data_names: Vec<String>,
    /// Which of them hold something that is deleted.
    pub system_files: bool,
    pub data_files: bool,
}

/// Told why an erase could not start ([`InstallUi::on_erase_failed`]).
pub type WhyHook = Box<dyn Fn(String)>;

/// Gets a stick card's answer ([`InstallUi::on_stick_pick`]).
pub type StickPickHook = Box<dyn Fn(StickPick)>;

/// Gets the first start's answer ([`InstallUi::on_first_pick`]).
pub type FirstPickHook = Rc<dyn Fn(Option<DisksPick>)>;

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
    pending_reopen: RefCell<Option<Vec<String>>>,
    /// The disks of the encrypted archive that was opened last: after a
    /// failure its disks are not looked for again (the secret is gone).
    old_group: RefCell<Vec<String>>,
    /// A restore whose archive's disks are being looked for.
    pending_old: RefCell<Option<StickPick>>,
    /// An old archive with a disk missing, and its disks that are there,
    /// until the person says that the missing one is lost.
    without: RefCell<Option<(StickPick, Vec<String>)>>,
    without_go: gtk4::Button,
    /// A stick card's pick being checked with a plan before it is kept
    /// ([`disk_cards::stick_plan_check`]).
    pending_card: RefCell<Option<StickPick>>,
    /// The first disk of a stick setup that may get a second one.
    stick_first: RefCell<Option<StickPick>>,
    /// Which question for the disks was the last one.
    disks_seq: std::cell::Cell<u64>,
    /// Which plan (or old archive) was asked for last.
    plan_seq: std::cell::Cell<u64>,
    /// "Erase" was pressed; alpd has not answered yet.
    starting: std::cell::Cell<bool>,
    /// "Use two hard disks" under More options; also what "Find the best
    /// option" sets. Off: a stick setup is never asked about a second disk
    /// (owner, 2026-12-22).
    two: gtk4::CheckButton,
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
    pending_erase: RefCell<Option<(Vec<Erasable>, String)>>,
    /// An erase started that way is running its start request.
    auto_start: std::cell::Cell<bool>,
    /// That erase could not start (alpd's words): wired in main.rs to the
    /// setup, which shows the Where page again with the reason.
    pub on_erase_failed: RefCell<Option<WhyHook>>,
    /// That erase started: the setup stops waiting; the progress shows.
    pub on_erase_started: RefCell<Option<Rc<dyn Fn()>>>,
    /// Setup v3: the system disk picked in the setup, for the photos page.
    setup_system: RefCell<Option<String>>,
    /// First start, password not sent yet: the pages only ask.
    pre: std::cell::Cell<bool>,
    /// Disks whose delete went through the delete screens in this list.
    agreed: RefCell<Vec<String>>,
    /// The plan shown says a disk to erase holds files.
    holds_files: std::cell::Cell<bool>,
    /// The 0.3 cards (alpd sent the disk rules), drawn in `cards_group`.
    cards: Rc<crate::disk_page::DiskPage>,
    cards_group: adw::PreferencesGroup,
    scenario: scenario::Page,
    after_scenario: RefCell<Option<After>>,
    cards_on: std::cell::Cell<bool>,
    /// The pick of step 1, with the delete confirmed for it (kept for the
    /// photos question after the password). Never cleared: it is only used
    /// for the same disk (`only_system_deletes`), and a new step 1 pick
    /// replaces it.
    system_pick: RefCell<disk_cards::Picked>,
    /// "Add a second hard disk?": the disks, and the two ways to use them.
    second_group: adw::PreferencesGroup,
    /// The picture and the line under it ("Your first disk is …").
    second_head: adw::PreferencesGroup,
    second_line: gtk4::Label,
    second_hero: gtk4::Image,
    /// Under the list: what the second disk is for, or that none is there.
    second_why: style::Note,
    second_rows: RefCell<Vec<(disk_cards::Card, adw::ActionRow, gtk4::CheckButton)>>,
    space_group: adw::PreferencesGroup,
    mirror: gtk4::ToggleButton,
    all_space: gtk4::ToggleButton,
    mode: std::cell::Cell<Mode>,
    view: std::cell::Cell<View>,
    title: gtk4::Label,
    refresh: gtk4::Button,
    place_group: adw::PreferencesGroup,
    tiles: way_tiles::WayTiles,
    /// The questions' page, for its width and its place on the screen.
    choose: adw::PreferencesPage,
    /// "Click a hard disk to choose it." in the bar under the cards.
    pick_hint: gtk4::Label,
    place_install: gtk4::CheckButton,
    place_keep: gtk4::CheckButton,
    /// The other ways (Restore, and under More options: inside this
    /// computer, Portable), in the same group as Install and Live.
    place_ways: Vec<(Way, gtk4::CheckButton)>,
    way: std::cell::Cell<Way>,
    best_row: gtk4::Button,
    /// The advice alpd sent with the disk list (`best`), and its page.
    best: RefCell<Value>,
    best_group: adw::PreferencesGroup,
    best_stage: Stage,
    /// "Disks we found" over the advice.
    found_group: adw::PreferencesGroup,
    found_rows: RefCell<Vec<adw::ActionRow>>,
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
    /// The steps of "Setting up ALP-OS.".
    ms: Milestones,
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
    let (_, _, title) = head;
    // "Step n of N · name" as on the centred setup pages (UX gate 0.2.87);
    // shown only during the first setup ([`InstallUi::sync_steps`]).
    let steps = style::steps(1, 1, "");
    steps.set_visible(false);
    b.append(&steps);
    // Demo 0.28: the question in the middle, no picture beside it.
    let title = style::text(title, &["title-1"], true);
    title.set_margin_top(style::px(12));
    title.set_max_width_chars(-1);
    // In a box of its own: the second disk's question puts a picture over it.
    let over = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .build();
    over.append(&title);
    b.append(&over);
    page.set_vexpand(true);
    style::widen(page, 960);
    b.append(page);
    let bar = gtk4::Box::builder().spacing(style::px(12)).build();
    // Widgets marked `start` sit at the left end (Back, Cancel, Refresh),
    // the notes in the middle, the other buttons on the right (demo 0.28).
    for w in buttons.iter().filter(|w| w.has_css_class("start")) {
        bar.append(*w);
    }
    let middle = gtk4::Box::builder()
        .hexpand(true)
        .valign(gtk4::Align::Center)
        .build();
    for w in buttons
        .iter()
        .filter(|w| !w.has_css_class("start") && w.is::<gtk4::Label>())
    {
        w.set_hexpand(true);
        if let Some(l) = w.downcast_ref::<gtk4::Label>() {
            l.set_justify(gtk4::Justification::Center);
        }
        middle.append(*w);
    }
    bar.append(&middle);
    for w in buttons
        .iter()
        .filter(|w| !w.has_css_class("start") && !w.is::<gtk4::Label>())
    {
        bar.append(*w);
    }
    // As wide as the demo's disk pages; the list scrolls, the buttons stay in
    // the bottom bar.
    let outer = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .build();
    style::edge(&b, 1146);
    b.set_margin_top(style::px(20));
    b.set_vexpand(true);
    outer.set_vexpand(true);
    outer.append(&b);
    outer.append(&style::foot_bar(bar.upcast_ref()));
    (outer, title)
}

/// Room over the title, where the second disk's question puts its picture
/// (called by lockdown's one GTK test).
#[cfg(test)]
pub(crate) fn a_picture_fits_over_the_title() {
    let page = adw::PreferencesPage::new();
    let (outer, title) = page_with(("", Tone::Blue, "t"), &page, &[]);
    let over = title.parent().and_downcast::<gtk4::Box>().unwrap();
    assert!(over.is_ancestor(&outer));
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
    /// The delete wizard's shade covers `over`: the whole window, top bar
    /// included (demo 0.28).
    pub fn cover_all(&self, over: &gtk4::Overlay) {
        self.cards.set_host(over);
    }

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
        let choose = adw::PreferencesPage::builder().css_classes(["ask"]).build();
        // 1. How it is set up (demo 0.28 "where").
        let place_group = adw::PreferencesGroup::new();
        let tiles = way_tiles::WayTiles::new(t);
        place_group.add(&tiles.root);
        let best_row = tiles.best.clone();
        let two = tiles.two.clone();
        let place_install = tiles.check(Way::Full);
        let place_keep = tiles.check(Way::Live);
        let place_ways: Vec<_> = [Way::Restore, Way::Internal, Way::Portable]
            .map(|w| (w, tiles.check(w)))
            .into();
        // "Find the best option for me": the advice, recommended first.
        // As in demo 0.28: the disks we found, then what we suggest.
        let found_group = adw::PreferencesGroup::builder()
            .title(t.t("install.best.found"))
            .description(t.t("install.best.connect"))
            .visible(false)
            .build();
        let best_group = adw::PreferencesGroup::builder()
            .title(t.t("install.best.suggest"))
            .visible(false)
            .build();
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
        let best_stage = Stage::new(On::Page, 1.35);
        best_stage.root.set_halign(gtk4::Align::Center);
        best_stage.root.set_margin_top(style::px(16));
        best_stage.root.set_margin_bottom(style::px(14));
        best_group.add(&best_stage.root);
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
                let u = target.borrow().upgrade();
                if let Some(u) = u {
                    u.card_picked(disk, action);
                }
            })
        });
        let cards_group = adw::PreferencesGroup::builder().visible(false).build();
        cards_group.add(&cards.root);
        // "Add a second hard disk?" (demo 0.28).
        let second_group = adw::PreferencesGroup::builder().visible(false).build();
        let second_head = adw::PreferencesGroup::builder().visible(false).build();
        let second_line = style::text("", &["dim-label"], true);
        second_head.add(&second_line);
        let second_why = style::Note::new("", "");
        let space_group = adw::PreferencesGroup::builder().visible(false).build();
        let (ways, mirror, all_space) = second::ways(&texts);
        space_group.add(&ways);
        choose.add(&place_group);
        choose.add(&found_group);
        choose.add(&best_group);
        choose.add(&cards_group);
        let scenario = scenario::Page::new(t);
        choose.add(&scenario.group);
        choose.add(&second_head);
        choose.add(&second_group);
        let why_group = adw::PreferencesGroup::new();
        why_group.add(&second_why.root);
        choose.add(&why_group);
        choose.add(&space_group);
        choose.add(&system_group);
        choose.add(&reopen_group);
        choose.add(&data_group);
        choose.add(&note_group);
        for g in [
            &place_group,
            &found_group,
            &best_group,
            &cards_group,
            &second_group,
        ] {
            motion::comes_in(g);
        }
        let choose_note = gtk4::Label::builder()
            .css_classes(["error"])
            .visible(false)
            .wrap(true)
            .build();
        let pick_hint = gtk4::Label::builder()
            .label(t.t("install.pick.hint"))
            .css_classes(["pick-hint"])
            .visible(false)
            .wrap(true)
            .build();
        {
            // What went wrong takes its place.
            let h = pick_hint.clone();
            choose_note.connect_label_notify(move |n| {
                n.set_visible(!n.label().is_empty());
                h.set_opacity(if n.label().is_empty() { 1.0 } else { 0.0 });
            });
        }
        // Shown when a disk of the old archive is missing (ADR 0041).
        let without_go = style::button(
            "folder-open-symbolic",
            &text(t, "restore.without", "Open without that disk"),
            &["pill"],
        );
        without_go.set_visible(false);
        // Cancel or Back: at the left end of the bottom bar (demo 0.28).
        let cancel = style::button(
            "go-previous-symbolic",
            &text(t, "common.cancel", "Cancel"),
            &["pill", "start"],
        );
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
                cancel.upcast_ref(),
                refresh.upcast_ref(),
                style::with_more(&choose_note).upcast_ref(),
                pick_hint.upcast_ref(),
                without_go.upcast_ref(),
                next.upcast_ref(),
            ],
        );

        // Only this question has a picture over its title, as in the demo.
        let second_hero = style::hero("alp:hdd", Tone::Blue);
        second_hero.set_visible(false);
        second_hero.set_margin_top(style::px(10));
        if let Some(b) = title.parent().and_downcast::<gtk4::Box>() {
            b.prepend(&second_hero);
        }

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
                "Files on these disks will be deleted. Copy anything you need first.",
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
            &["pill", "cancel-big", "start"],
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
        let ms = Milestones::new(
            &["build.disk", "build.os", "build.archive", "build.gallery"].map(|k| t.t(k)),
        );
        let step = style::text("", &["lead"], true);
        let done = gtk4::Button::builder()
            .css_classes(["pill", "suggested-action"])
            .visible(false)
            .halign(gtk4::Align::Center)
            .build();
        let progress = style::scroll(&style::panel(
            &[
                style::text(&t.t("build.title"), &["title-1"], true).upcast_ref(),
                style::text(&t.t("build.sub"), &["lead"], true).upcast_ref(),
                ms.root.upcast_ref(),
                step.upcast_ref(),
                done.upcast_ref(),
            ],
            crate::style::SETUP_W,
        ));
        // The delete wizard covers the whole page, not only the cards; main.rs
        // moves it over the top bar too ([`InstallUi::cover_all`]).
        let choose_host = gtk4::Overlay::builder().child(&choose_box).build();
        cards.set_host(&choose_host);
        stack.add_named(&choose_host, Some("install"));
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
            old_group: RefCell::new(Vec::new()),
            pending_old: RefCell::new(None),
            without: RefCell::new(None),
            without_go,
            pending_card: RefCell::new(None),
            stick_first: RefCell::new(None),
            disks_seq: std::cell::Cell::default(),
            plan_seq: std::cell::Cell::default(),
            starting: std::cell::Cell::default(),
            two: two.clone(),
            stick_kind: std::cell::Cell::new(None),
            stick_enc: std::cell::Cell::new(None),
            auto_start: std::cell::Cell::new(false),
            on_erase_failed: RefCell::new(None),
            on_erase_started: RefCell::new(None),
            on_first_pick: RefCell::new(None),
            on_system_pick: RefCell::new(None),
            setup_system: RefCell::new(None),
            pre: std::cell::Cell::new(false),
            agreed: RefCell::new(Vec::new()),
            holds_files: std::cell::Cell::new(false),
            cards,
            cards_group,
            scenario,
            after_scenario: RefCell::new(None),
            cards_on: std::cell::Cell::new(false),
            system_pick: RefCell::default(),
            second_group,
            second_head,
            second_line,
            second_hero,
            second_why,
            second_rows: RefCell::new(Vec::new()),
            space_group,
            mirror: mirror.clone(),
            all_space: all_space.clone(),
            mode: std::cell::Cell::new(Mode::Settings),
            view: std::cell::Cell::new(View::Place),
            title,
            refresh: refresh.clone(),
            place_group,
            tiles,
            choose: choose.clone(),
            pick_hint: pick_hint.clone(),
            place_install: place_install.clone(),
            place_keep: place_keep.clone(),
            place_ways: place_ways.clone(),
            way: std::cell::Cell::new(Way::Full),
            best_row: best_row.clone(),
            best: RefCell::new(Value::Null),
            best_group,
            best_stage,
            found_group,
            found_rows: RefCell::new(Vec::new()),
            best_rows: RefCell::new(Vec::new()),
            keep_os: keep_os.clone(),
            keep_os_row,
            system_checks: RefCell::new(Vec::new()),
            cancel: cancel.clone(),
            texts,
            client,
            tx,
            stack: stack.clone(),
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
            ms,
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
                        u.show_view(View::Found);
                        return;
                    }
                    // Back to the disks.
                    (View::Scenario, _) => {
                        u.show_view(View::Photos);
                        return;
                    }
                    (View::Found, _) => {
                        u.show_view(View::Place);
                        return;
                    }
                    (_, Mode::FirstStart | Mode::SetupPhotos) => {
                        // Before the password is sent: back to it.
                        let f = u.on_first_pick.borrow().clone();
                        if let Some(f) = f.filter(|_| u.pre.get()) {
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
            let st = stack.clone();
            back.connect_clicked(move |_| st.set_visible_child_name("install"));
        }
        {
            let u = ui.clone();
            next.connect_clicked(move |_| u.advance());
            let u = ui.clone();
            ui.tiles.go.connect_clicked(move |_| u.advance());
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
                            .find(|(_, _, on)| on.is_active())
                            .map(|(c, _, _)| (c.disk.clone(), c.buttons[0].clone()));
                        // What is on it goes only after LAST CHANCE!.
                        if let Some((n, b)) = &two
                            && b.deletes()
                            && !u.agreed.borrow().contains(n)
                        {
                            u.changed_since();
                            return;
                        }
                        let two = two.map(|(n, b)| (n, b.action));
                        if let Some(way) = u.stick_way() {
                            u.stick_two_picked(way, two);
                            return;
                        }
                        let mut ch = u.choice.borrow_mut();
                        ch.data.truncate(1);
                        ch.all_space = false;
                        // A second disk picked before is forgotten.
                        let (mut os, mut old) = (ch.delete_os.clone(), ch.destroy.clone());
                        for l in [&mut os, &mut old] {
                            l.retain(|d| ch.system.as_ref() == Some(d) || ch.data.contains(d));
                        }
                        if let Some((n, a)) = two {
                            let p = disk_cards::picked(Page::FullArchive, &n, &a);
                            let p = p.unwrap_or_default();
                            os.extend(p.delete_os);
                            old.extend(p.destroy);
                            ch.data.push(n);
                            ch.all_space = u.all_space.is_active();
                        }
                        ch.delete_os = os;
                        ch.destroy = old;
                    }
                    View::Found => {
                        u.show_view(View::Best);
                        return;
                    }
                    View::Best => return,
                    View::Scenario => {
                        u.advance_from_scenario();
                        return;
                    }
                    View::System | View::Photos => {}
                }
                u.next.set_sensitive(false);
                u.choose_note.set_label("");
                let my = u.new_plan();
                let body = u.body();
                u.call(move |c| InstallMsg::Plan(my, c.post("live/install/plan", &body)));
            }
        }
    }

    /// A card's button (after the delete wizard for a red one): the answer
    /// to this question, then on at once (the demo has no Next here).
    fn card_picked(self: &Rc<Self>, disk: &str, action: &Value) {
        if let Some(way) = self.stick_way() {
            let pick = disk_cards::stick_pick(&self.disks.borrow(), way, disk, action);
            let Some(p) = pick else {
                self.changed_since();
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
            // By hand or with help only, and only with a disk for it there.
            if self.two.is_active()
                && !p.reopen
                && !self.stick_after_pw.get()
                && !disk_cards::stick_second_disks(&self.disks.borrow(), way, disk).is_empty()
            {
                self.choice.borrow_mut().data = vec![disk.to_string()];
                *self.stick_first.borrow_mut() = Some(p);
                self.show_view(View::Second);
                return;
            }
            self.check_card(p);
            return;
        }
        let Some(page) = self.card_page() else {
            return;
        };
        let Some(p) = disk_cards::picked(page, disk, action) else {
            return;
        };
        // `disk_page` reports a delete only after LAST CHANCE!.
        if matches!(action["do"].as_str(), Some("delete" | "destroy")) {
            self.agree(disk);
        }
        if p.system.is_some() {
            self.pick_system(p.system.clone());
            *self.system_pick.borrow_mut() = p;
            let mut ch = self.choice.borrow_mut();
            self.only_system_deletes(&mut ch);
            drop(ch);
            self.advance();
            return;
        }
        {
            let mut ch = self.choice.borrow_mut();
            ch.data = p.data.into_iter().collect();
            ch.reopen = p.reopen.into_iter().collect();
            ch.all_space = false;
            self.only_system_deletes(&mut ch);
            ch.delete_os.extend(p.delete_os);
            ch.destroy.extend(p.destroy);
        }
        if let Some(body) = self.old_to_look_at() {
            let my = self.new_plan();
            self.choose_note.set_label("");
            self.call(move |c| InstallMsg::Old(my, c.post("live/archive/test-old", &body)));
            return;
        }
        // Always asked for a new archive, also with no other disk there: two
        // disks are the way that survives a broken one, and it is chosen
        // here (owner 2026-12-22, ADR 0055).
        let new = !self.choice.borrow().data.is_empty();
        if page == Page::FullArchive && new {
            self.show_view(View::Second);
            return;
        }
        self.advance();
    }

    /// The delete screens were gone through for `disk`, to the last yes.
    fn agree(&self, disk: &str) {
        let mut agreed = self.agreed.borrow_mut();
        if !agreed.iter().any(|d| d == disk) {
            agreed.push(disk.to_string());
        }
    }

    /// Of the confirmed deletes only the one on the disk picked for ALP-OS.
    fn only_system_deletes(&self, ch: &mut Choice) {
        let p = self.system_pick.borrow();
        let system = ch.system.clone();
        let of = |d: &Option<String>| {
            d.iter()
                .filter(|d| system.as_ref() == Some(*d))
                .cloned()
                .collect()
        };
        ch.delete_os = of(&p.delete_os);
        ch.destroy = of(&p.destroy);
    }

    /// Checked with a plan first: what the installer would do must be this
    /// very pick (the card's delete included).
    fn check_card(self: &Rc<Self>, p: StickPick) {
        self.choose_note.set_label("");
        self.without_go.set_visible(false);
        self.next.set_sensitive(false);
        // Without encryption the disks say themselves which archive they
        // hold; an encrypted one says it once its secret is typed.
        if p.reopen && !p.encrypted {
            let body = json!({"disk": p.disk.disk});
            let my = self.new_plan();
            *self.pending_old.borrow_mut() = Some(p);
            self.call(move |c| InstallMsg::Old(my, c.post("live/archive/test-old", &body)));
            return;
        }
        let known = self.old_group.borrow().clone();
        let p = match self.stick_after_pw.get() {
            true => p.clone().with_old(&known).unwrap_or(p),
            false => p,
        };
        self.plan_card(p);
    }

    /// An old archive without encryption picked for a system on its own disk:
    /// it says itself which disks it is on.
    fn old_to_look_at(&self) -> Option<Value> {
        let ch = self.choice.borrow();
        let disk = ch.reopen.first()?;
        let plain = |d: &&Disk| d.name == *disk && !d.old_encrypted;
        self.disks.borrow().iter().find(plain)?;
        Some(json!({"disk": disk}))
    }

    /// Which disks it is on: all of them are opened again, or the person
    /// connects the missing one.
    fn full_old_found(self: &Rc<Self>, r: Result<Value, ApiError>) {
        let old = match r {
            Ok(v) => alp_screen::restore_view::old_disks(&v),
            Err(e) => {
                self.sync_next();
                self.choose_note
                    .set_label(&crate::setup::error_text(&self.texts, &e));
                return;
            }
        };
        let asked = self.choice.borrow().reopen.first().cloned();
        if !asked.is_some_and(|d| old.disks.contains(&d)) {
            self.changed_since();
            return;
        }
        if old.missing > 0 {
            self.sync_next();
            self.choose_note
                .set_label(&self.texts.t("restore.missing.plain"));
            return;
        }
        self.choice.borrow_mut().reopen = old.disks;
        self.advance();
    }

    /// The disks of an old archive without encryption were found: all of
    /// them go into the plan, or the person connects the missing one.
    fn old_found(self: &Rc<Self>, p: StickPick, r: Result<Value, ApiError>) {
        let old = match r {
            Ok(v) => alp_screen::restore_view::old_disks(&v),
            Err(e) => {
                self.sync_next();
                self.choose_note
                    .set_label(&crate::setup::error_text(&self.texts, &e));
                return;
            }
        };
        if old.missing > 0 {
            self.sync_next();
            self.choose_note.set_label(&text(
                &self.texts,
                "restore.missing.plain",
                "This archive is on more than one disk. Connect its other disk too, then check again. Is it lost for good? Without it you can look at your files and copy them to another disk, but nothing new is saved.",
            ));
            *self.without.borrow_mut() = Some((p, old.disks));
            self.without_go.set_visible(true);
            return;
        }
        self.plan_old(p, old.disks);
    }

    /// The old archive `p` with its connected `disks` goes into the plan.
    fn plan_old(self: &Rc<Self>, p: StickPick, disks: Vec<String>) {
        match p.with_old(&disks) {
            Some(p) => self.plan_card(p),
            None => {
                self.changed_since();
            }
        }
    }

    /// The number of a new question about a plan or an old archive. What
    /// waited for the one before is forgotten: its answer comes too late.
    pub fn new_plan(&self) -> u64 {
        self.pending_card.borrow_mut().take();
        self.pending_old.borrow_mut().take();
        self.pending_erase.borrow_mut().take();
        self.pending_reopen.borrow_mut().take();
        let my = self.plan_seq.get().wrapping_add(1);
        self.plan_seq.set(my);
        my
    }

    fn plan_card(self: &Rc<Self>, p: StickPick) {
        let body = disk_cards::stick_plan_body(&p);
        let my = self.new_plan();
        *self.pending_card.borrow_mut() = Some(p);
        self.call(move |c| InstallMsg::Plan(my, c.post("live/install/plan", &body)));
    }

    /// "Add a second hard disk?" answered while running from the stick.
    fn stick_two_picked(self: &Rc<Self>, way: StickWay, two: Option<(String, Value)>) {
        // Kept: a plan that failed is asked for again with the same pair.
        let first = self.stick_first.borrow().clone();
        let pick = match (first, two) {
            (Some(p), Some((n, a))) => p.with_second(
                &self.disks.borrow(),
                way,
                &n,
                &a,
                self.all_space.is_active(),
            ),
            (p, _) => p,
        };
        match pick {
            Some(p) => self.check_card(p),
            None => {
                self.show_view(View::Photos);
                self.changed_since();
            }
        }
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
            View::Place | View::Second | View::Found | View::Best | View::Scenario => None,
        }
    }

    /// Draws the cards of this question, or "Add a second hard disk?".
    fn sync_cards(self: &Rc<Self>, v: View) {
        let page = self.card_page().filter(|_| self.cards_on.get());
        self.cards_group.set_visible(page.is_some());
        let system = self.choice.try_borrow().ok().and_then(|c| c.system.clone());
        if let Some(page) = page {
            // The cards have the demo's heading of their own.
            self.title.set_visible(false);
            let c = match self.stick_way() {
                Some(way) if self.stick_after_pw.get() => {
                    let (kind, enc) = (self.stick_kind.get(), self.stick_enc.get());
                    let fit = disk_cards::same_kind(&self.disks.borrow(), way, kind, enc);
                    disk_cards::stick_cards(&fit, way)
                }
                Some(way) => disk_cards::stick_cards(&self.disks.borrow(), way),
                None => disk_cards::cards_for(&self.disks.borrow(), page, system.as_deref()),
            };
            self.cards.show_cards(c, page);
        }
        self.second_hero.set_visible(v == View::Second);
        self.second_head.set_visible(v == View::Second);
        self.second_group.set_visible(v == View::Second);
        if v != View::Second {
            self.space_group.set_visible(false);
            self.second_why.set("");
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
        self.second_line.set_label(
            &text(
                t,
                "install.two.sub",
                "Your ALP-Archive can use two hard disks. Your first disk is {name}.",
            )
            .replace("{name}", &first_name),
        );
        for (_, r, _) in self.second_rows.borrow_mut().drain(..) {
            self.second_group.remove(&r);
        }
        let list = match self.stick_way() {
            Some(way) => disk_cards::stick_second_disks(&self.disks.borrow(), way, &first),
            None => disk_cards::second_disks(&self.disks.borrow(), &first, system.as_deref()),
        };
        self.second_why.set(&t.t(if list.is_empty() {
            "install.two.why.none"
        } else {
            "install.two.why"
        }));
        for c in list {
            // One that is not empty is picked through the delete screens.
            let (u, card) = (self.clone(), c.clone());
            let (row, check) = second::row(t, &c, move || u.ask_second(&card));
            let (u, name) = (self.clone(), c.disk.clone());
            check.connect_toggled(move |b| {
                // One second disk at most; a second click takes it away.
                if b.is_active() {
                    for (c, _, other) in u.second_rows.borrow().iter() {
                        if c.disk != name {
                            other.set_active(false);
                        }
                    }
                }
                u.sync_second();
            });
            self.second_group.add(&row);
            self.second_rows.borrow_mut().push((c, row, check));
        }
        // The second copy is the default each time (owner 2026-12-21).
        self.mirror.set_active(true);
        self.sync_second();
    }

    /// The delete screens for a second disk that is not empty; it is picked
    /// only once they were gone through, and only while it is still that
    /// very disk with that very offer.
    fn ask_second(self: &Rc<Self>, card: &disk_cards::Card) {
        let (u, was) = (self.clone(), card.clone());
        self.cards.ask_delete(
            card,
            &card.buttons[0].action,
            true,
            self.second_group.upcast_ref(),
            move |ok| {
                let check = u
                    .second_rows
                    .borrow()
                    .iter()
                    .find(|(c, _, _)| *c == was)
                    .map(|(_, _, check)| check.clone());
                if let (true, Some(check)) = (ok, check) {
                    u.agree(&was.disk);
                    check.set_active(true);
                }
            },
        );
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
        // The two ways below speak for themselves once a disk is picked.
        self.second_why.root.set_visible(!picked);
        // Blue in both answers, as in the demo; what is recommended stands
        // in the note over it.
        self.next.add_css_class("suggested-action");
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

    /// "Disks we found": each disk, where it is and what is on it.
    fn sync_found(&self) {
        let mut rows = self.found_rows.borrow_mut();
        for r in rows.drain(..) {
            self.found_group.remove(&r);
        }
        let t = &self.texts;
        for d in self.disks.borrow().iter() {
            let name = if d.model.is_empty() {
                &d.name
            } else {
                &d.model
            };
            let inside = d.internal.unwrap_or(!d.usb);
            let (key, disk_name) = install::plain_contents(&d.contents);
            let on_it = match d.reason.as_ref() {
                _ if d.reopenable => t.t("install.best.old"),
                Some((k, s)) if d.contents.is_empty() && !d.usable => text(t, k, s),
                _ => {
                    let words = t.t_or(&format!("disk.has.{key}"), "disk.has.files");
                    match disk_name {
                        Some(n) => format!("{words} ({n})"),
                        None => words,
                    }
                }
            };
            let row = adw::ActionRow::builder()
                .title(gtk4::glib::markup_escape_text(&format!(
                    "{name} · {}",
                    d.size
                )))
                .subtitle(gtk4::glib::markup_escape_text(&format!(
                    "{} · {on_it}",
                    t.t(if inside {
                        "install.best.inside"
                    } else {
                        "install.best.plugged"
                    })
                )))
                .subtitle_lines(0)
                .build();
            row.add_prefix(&style::chip(
                if inside { "alp:disk" } else { "alp:usbs" },
                Tone::Blue,
                20,
            ));
            self.found_group.add(&row);
            rows.push(row);
        }
    }

    /// "Find the best option for me": alpd's advice (`best`), the
    /// recommended way first; Choose ticks that way on the first page.
    /// Nothing is changed by looking.
    fn sync_best(self: &Rc<Self>) {
        self.sync_found();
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
        // Closed after a restart: its button would do nothing.
        let list: Vec<(Way, Value)> = list
            .into_iter()
            .filter_map(|c| Some((c["way"].as_str().and_then(Way::from_best)?, c)))
            .filter(|(way, _)| *way != Way::Full || !self.full_closed())
            .collect();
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
        self.best_picture(list.first().map(|(_, c)| c));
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
        for (i, (way, c)) in list.iter().enumerate() {
            let way = *way;
            let title = match way {
                Way::Full => way_tiles::pc_words(t, "install.way.full"),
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
                row.add_suffix(
                    &gtk4::Label::builder()
                        .label(t.t("install.best.rec"))
                        .css_classes(["pill-chip", "tone-ok"])
                        .valign(gtk4::Align::Center)
                        .build(),
                );
            }
            let choose = gtk4::Button::builder()
                .label(text(t, "install.best.choose", "Choose"))
                .valign(gtk4::Align::Center)
                .css_classes(if i == 0 {
                    vec!["pill", "suggested-action"]
                } else {
                    vec!["pill"]
                })
                .build();
            row.add_prefix(&style::chip(
                match way {
                    Way::Full => "alp:laptoptop",
                    Way::Internal => "alp:hddin",
                    _ => "alp:usbalp",
                },
                Tone::Blue,
                24,
            ));
            let u = self.clone();
            choose.connect_clicked(move |_| {
                let check = match way {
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
                // With help there is a word about a second disk, when one
                // is there.
                u.two.set_active(u.two.is_visible());
                u.show_view(View::Place);
            });
            row.add_suffix(&choose);
            self.best_group.add(&row);
            rows.push(row);
        }
    }

    /// The recommended way as the demo's moving picture.
    fn best_picture(&self, first: Option<&Value>) {
        let t = &self.texts;
        let disks = self.disks.borrow();
        let archive = first.and_then(|c| disks.iter().find(|d| c["archive"] == d.name.as_str()));
        let way = first
            .and_then(|c| c["way"].as_str())
            .and_then(Way::from_best);
        let inside = archive.is_some_and(|d| d.internal.unwrap_or(!d.usb));
        let (plan, lines) = match way {
            Some(Way::Full)
                if archive.is_some_and(|d| {
                    first.is_some_and(|c| {
                        c["system"] == d.name.as_str() || c["deletes"] == d.name.as_str()
                    })
                }) =>
            {
                (Shared, ["b1", "b2", "same"])
            }
            Some(Way::Full) => (Installed { inside }, ["b1", "b2", "b3"]),
            Some(Way::Internal) => (Stick { inside: true }, ["c1", "c2", "c3"]),
            Some(Way::Live) => (Stick { inside: false }, ["a1", "a2", "a3"]),
            _ => {
                self.best_stage.root.set_visible(false);
                return;
            }
        };
        self.best_stage.root.set_visible(true);
        self.best_stage.show(Picture::Best {
            on: crate::style::motion::computer(),
            plan,
            kind: scenario::kind(archive),
            names: ["disk.map.os", "disk.map.archive"].map(|k| t.t(k)),
            lines: lines.map(|k| t.t(&format!("scene.best.{k}"))),
        });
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
    /// photos page, and the delete confirmed for it.
    fn fresh_choice(&self) -> Choice {
        let mut ch = Choice {
            first_start: self.mode.get() == Mode::FirstStart,
            system: self.photos_system(),
            ..Choice::default()
        };
        self.only_system_deletes(&mut ch);
        ch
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
            ui.without_go.connect_clicked(move |b| {
                b.set_visible(false);
                let waiting = u.without.borrow_mut().take();
                if let Some((mut p, disks)) = waiting {
                    p.without_lost = true;
                    u.choose_note.set_label("");
                    u.plan_old(p, disks);
                }
            });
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
                .connect_clicked(move |_| u.show_view(View::Found));
            let u = ui.clone();
            ui.keep_os.connect_active_notify(move |_| u.sync_best());
        }
        {
            // The slide only counts at the very end; letting go earlier
            // springs back.
            let u = ui.clone();
            slide.connect_value_changed(move |_| u.sync_go());
        }
        {
            let u = ui.clone();
            go.connect_clicked(move |b| {
                if matches!(u.mode.get(), Mode::FirstStart | Mode::SetupPhotos) && u.pre.get() {
                    u.first_picked(false);
                    return;
                }
                if u.starting.replace(true) {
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
    pub fn erase_picked(self: &Rc<Self>, disks: &[Erasable], internal: Option<bool>) {
        self.card_erase.set(false);
        let choice = Choice {
            internal,
            ..Choice::default()
        };
        self.erase_disks(disks, choice, "");
    }

    /// [`Self::erase_picked`] for a stick card's disks, with the deletes
    /// confirmed in the delete wizard.
    pub fn erase_card(self: &Rc<Self>, p: &StickPick) {
        self.card_erase.set(true);
        let choice = Choice {
            delete_os: p.delete_os.clone(),
            destroy: p.destroy.clone(),
            internal: Some(p.internal),
            all_space: p.all_space,
            ..Choice::default()
        };
        self.erase_disks(&p.disks(), choice, &p.token);
    }

    /// Whether the erase that failed came from a stick card.
    pub fn erase_was_card(&self) -> bool {
        self.card_erase.get()
    }

    /// `agreed`: the token of the plan the person said yes to.
    fn erase_disks(self: &Rc<Self>, disks: &[Erasable], choice: Choice, agreed: &str) {
        self.mode.set(Mode::Pool);
        self.pre.set(false);
        self.keep_running.set(true);
        self.stick_kind.set(Some(false));
        *self.choice.borrow_mut() = Choice {
            data: disks.iter().map(|e| e.disk.clone()).collect(),
            ..choice
        };
        let my = self.new_plan();
        *self.pending_erase.borrow_mut() = Some((disks.to_vec(), agreed.to_string()));
        let body = self.body();
        self.call(move |c| InstallMsg::Plan(my, c.post("live/install/plan", &body)));
    }

    /// Another card, picked after the password was saved (the first disk
    /// could not be prepared): the setup's summary is behind, so the
    /// plan is shown for confirming; nothing starts by itself.
    fn ask_erase(self: &Rc<Self>, p: &StickPick) {
        self.mode.set(Mode::Pool);
        self.pre.set(false);
        let my = self.new_plan();
        self.card_erase.set(true);
        self.stick_kind.set(Some(false));
        *self.choice.borrow_mut() = Choice {
            data: vec![p.disk.disk.clone()],
            delete_os: p.delete_os.clone(),
            destroy: p.destroy.clone(),
            internal: Some(p.internal),
            ..Choice::default()
        };
        let body = self.body();
        self.call(move |c| InstallMsg::Plan(my, c.post("live/install/plan", &body)));
    }

    /// The restore picked on a stick card, after the password was sent:
    /// planned again, then started when the plan erases nothing and opens
    /// that archive ([`install::reopen_starts_unasked`]); else refused.
    pub fn reopen_picked(self: &Rc<Self>, p: &StickPick) {
        let disks = p.old_names();
        self.old_group.replace(if p.encrypted {
            disks.clone()
        } else {
            Vec::new()
        });
        // Only stick cards reopen: a failure shows the cards again.
        self.card_erase.set(true);
        self.mode.set(Mode::Pool);
        self.pre.set(false);
        self.keep_running.set(true);
        *self.choice.borrow_mut() = Choice {
            reopen: disks.clone(),
            ..Choice::default()
        };
        let my = self.new_plan();
        *self.pending_reopen.borrow_mut() = Some(disks);
        self.stick_kind.set(Some(true));
        self.stick_enc.set(Some(p.encrypted));
        let body = self.body();
        self.call(move |c| InstallMsg::Plan(my, c.post("live/install/plan", &body)));
    }

    /// A stick card's pick, checked with its plan: on to the password (or,
    /// with the password saved, planned and shown for confirming).
    fn stick_checked(self: &Rc<Self>, p: StickPick) {
        if self.stick_after_pw.get() {
            if p.reopen {
                self.reopen_picked(&p);
            } else {
                self.ask_erase(&p);
            }
            return;
        }
        // An archive inside this computer had its own word about the stick
        // on the way here.
        let next = !(p.internal && !p.reopen);
        *self.after_scenario.borrow_mut() = Some(After::Stick(Box::new(p)));
        if next {
            self.show_view(View::Scenario);
        } else {
            self.advance_from_scenario();
        }
    }

    fn advance_from_scenario(self: &Rc<Self>) {
        // Kept: Back from the next page comes here again.
        let after = self.after_scenario.borrow().clone();
        match after {
            Some(After::Stick(p)) => {
                let hook = self.on_stick_pick.take();
                if let Some(f) = &hook {
                    f(*p);
                }
                *self.on_stick_pick.borrow_mut() = hook;
            }
            Some(After::First) => self.first_picked(true),
            None => self.show_view(View::Photos),
        }
    }

    /// The disks of the answer, as the picture shows them.
    fn scenario_title(&self) -> String {
        let after = self.after_scenario.borrow().clone();
        let s = match after {
            Some(After::Stick(p)) if p.reopen => Scenario::Restore {
                disks: p.disk_names(),
                lost: p.without_lost,
            },
            Some(After::Stick(p)) => Scenario::Live {
                disks: p.disk_names(),
            },
            _ => {
                let ch = self.choice.borrow();
                let system = ch.system.clone().unwrap_or_default();
                let data: Vec<String> = ch.data.iter().chain(&ch.reopen).cloned().collect();
                if data.is_empty() || data == [system.clone()] {
                    Scenario::Shared { disk: system }
                } else {
                    Scenario::Apart { system, data }
                }
            }
        };
        self.scenario.show(&self.texts, &s, &self.disks.borrow())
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
    /// picked disk could not be prepared (`why`): another card is asked
    /// about before anything is erased.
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
            // The tile follows its answer.
            c.set_sensitive(ready);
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
    fn start_confirmed(&self, disks: &[Erasable], agreed: &str, p: &Plan) -> bool {
        if !install::plan_starts_unasked(p, disks, self.choice.borrow().all_space, agreed) {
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

    /// The answer of these pages with the disks' names.
    fn disks_pick(
        &self,
        erase: Vec<String>,
        token: String,
        strong: bool,
        agreed: bool,
    ) -> DisksPick {
        let c = self.choice.borrow();
        let disks = self.disks.borrow();
        let name = |n: &String| match disks.iter().find(|d| d.name == *n) {
            Some(d) if !d.model.is_empty() => format!("{}, {}", d.model, d.size),
            Some(d) => format!("{n}, {}", d.size),
            None => n.clone(),
        };
        // The list names nothing on a disk with a system or an old archive.
        let full = |n: &String| {
            c.delete_os.contains(n)
                || c.destroy.contains(n)
                || disks.iter().any(|d| d.name == *n && !d.contents.is_empty())
        };
        DisksPick {
            system_files: c.system.as_ref().is_some_and(full),
            data_files: c.data.iter().any(full),
            choice: self.body(),
            erase,
            token,
            holds_files: strong,
            agreed,
            system_name: c.system.as_ref().map(name).unwrap_or_default(),
            data_names: c.data.iter().chain(&c.reopen).map(name).collect(),
        }
    }

    /// The first start's answer, confirmed on these pages; `agreed`: every
    /// delete was confirmed on the cards.
    fn first_picked(&self, agreed: bool) {
        let pick = self.disks_pick(
            self.shown.borrow().clone(),
            self.token.borrow().clone(),
            self.holds_files.get(),
            agreed,
        );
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
        body["confirm_erase"] = json!(pick.erase);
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
                // In the first setup the top bar says where this is, and
                // hides this line itself.
                if n == 0 {
                    s.set_visible(false);
                }
            }
            if n > 0 {
                let words = crate::setup::step_words(&self.texts, n, of, key);
                style::set_steps(&p, n, of, &words);
            }
        }
    }

    fn start(self: &Rc<Self>, view: View) {
        self.sync_steps();
        let first = self.mode.get() == Mode::FirstStart;
        *self.choice.borrow_mut() = self.fresh_choice();
        if !first {
            self.pre.set(false);
        }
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
        // Another question starts at its top, not where the last one was
        // scrolled to.
        if self.view.get() != v
            && let Some(p) = self.stack.child_by_name("install")
        {
            style::scroll_top(&p);
        }
        self.view.set(v);
        self.title.set_label(&match v {
            View::Place => text(
                t,
                "install.how.title",
                "How do you want to set up ALP-OS and Archive?",
            ),
            View::Found | View::Best => t.t("install.best.page"),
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
            View::Scenario => self.scenario_title(),
        });
        self.scenario.group.set_visible(v == View::Scenario);
        self.title.set_visible(true);
        self.place_group.set_visible(v == View::Place);
        self.tiles.name_computer(t);
        self.best_group.set_visible(v == View::Best);
        self.found_group.set_visible(v == View::Found);
        self.system_group.set_visible(v == View::System);
        self.data_group.set_visible(v == View::Photos);
        let old = !self.reopen_checks.borrow().is_empty();
        self.reopen_group
            .set_visible(v == View::Photos && old && !self.keep_running.get());
        self.on_system.root.set_visible(false);
        self.refresh
            .set_visible(!matches!(v, View::Place | View::Scenario));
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
        self.pick_hint.set_visible(cards);
        // As wide as the demo's page, and in the middle of the screen while
        // it is shorter than that; the ways stand at the top.
        style::widen(
            &self.choose,
            match v {
                View::Place => 936,
                View::System | View::Photos if cards => 1144,
                View::Second => 664,
                _ => 984,
            },
        );
        if let Some(b) = self.choose.parent() {
            b.set_valign(if v == View::Place {
                gtk4::Align::Fill
            } else {
                gtk4::Align::Center
            });
        }
        if cards || v == View::Second {
            self.system_group.set_visible(false);
            self.data_group.set_visible(false);
            self.reopen_group.set_visible(false);
        }
        // On the archive's cards the button is the way without a disk of its
        // own: it says so, and stands back (the demo's "Add a hard disk
        // later" there).
        let no_disk = cards && v == View::Photos && !self.keep_running.get();
        style::set_button_text(
            &self.next,
            &if no_disk {
                t.t("install.keep.system")
            } else {
                text(t, "common.continue", "Continue")
            },
        );
        if no_disk {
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
            self.only_system_deletes(&mut ch);
        }
        self.sync_cards(v);
        if matches!(v, View::Found | View::Best) {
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
            View::Found => !self.disks.borrow().is_empty(),
            View::Best => false,
            View::System => ch.system.is_some(),
            // First start, or installing (setup v3): none ticked keeps the
            // photos on the system disk.
            View::Photos if ch.first_start || self.mode.get() == Mode::SetupPhotos => true,
            // Keeping the stick needs a disk for the photos (the installer
            // refuses without one).
            View::Photos => !self.keep_running.get() || !ch.data.is_empty(),
            // "Use one hard disk" or Continue: always an answer.
            View::Second | View::Scenario => true,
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
        let my = self.disks_seq.get().wrapping_add(1);
        self.disks_seq.set(my);
        self.call(move |c| InstallMsg::Disks(my, c.get("live/install/disks")));
    }

    /// The number the next answer about the disks must have.
    #[cfg(test)]
    pub fn asked_disks(&self) -> u64 {
        self.disks_seq.get()
    }

    /// Refresh: the list again, keeping what is still there and ticked.
    fn reload(self: &Rc<Self>) {
        self.refresh.set_sensitive(false);
        self.load();
    }

    /// What was picked is not there any more: a new list, and why.
    fn changed_since(self: &Rc<Self>) {
        // First: asking for the list clears the line.
        self.reload();
        self.choose_note.set_label(&text(
            &self.texts,
            "install.stick.changed",
            "The disks changed. Choose again.",
        ));
    }

    pub fn handle(self: &Rc<Self>, m: InstallMsg) {
        let err = |e: ApiError| self.texts.err(&e.key, &e.message);
        match m {
            // An older list than the one asked for last.
            InstallMsg::Disks(my, _) if my != self.disks_seq.get() => {}
            InstallMsg::Disks(_, Ok(w)) => {
                *self.best.borrow_mut() = w["best"].clone();
                self.show_disks(&install::disks(&w));
            }
            // Still offer "Keep running from this USB stick" when the list
            // cannot be read (laptop report 0.2.81: an empty page).
            InstallMsg::Disks(_, Err(e)) => {
                *self.best.borrow_mut() = Value::Null;
                self.show_disks(&[]);
                self.choose_note.set_label(&err(e));
            }
            // About a card or a choice that is not the last one any more.
            InstallMsg::Plan(my, _) | InstallMsg::Old(my, _) if my != self.plan_seq.get() => {}
            InstallMsg::Old(_, r) => {
                let waiting = self.pending_old.borrow_mut().take();
                match waiting {
                    Some(p) => self.old_found(p, r),
                    None => self.full_old_found(r),
                }
            }
            InstallMsg::Plan(_, Ok(w)) if self.pending_card.borrow().is_some() => {
                let p = install::plan(&w);
                let Some(card) = self.pending_card.borrow_mut().take() else {
                    return;
                };
                match disk_cards::stick_plan_check(&card, &p) {
                    Some(ok) => self.stick_checked(ok),
                    None => {
                        self.changed_since();
                    }
                }
            }
            InstallMsg::Plan(_, Err(e)) if self.pending_card.borrow().is_some() => {
                self.pending_card.borrow_mut().take();
                self.sync_next();
                self.choose_note.set_label(&err(e));
            }
            InstallMsg::Plan(_, Ok(w)) if self.pending_reopen.borrow().is_some() => {
                let p = install::plan(&w);
                let disks = self.pending_reopen.borrow_mut().take().unwrap_or_default();
                if install::reopen_starts_unasked(&p, &disks) {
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
            InstallMsg::Plan(_, Ok(w)) => {
                let p = install::plan(&w);
                let pending = self.pending_erase.borrow_mut().take();
                match pending {
                    Some((e, agreed)) if self.start_confirmed(&e, &agreed, &p) => {}
                    Some(_) => {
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
            InstallMsg::Plan(_, Err(e)) => {
                let reopen = self.pending_reopen.borrow_mut().take().is_some();
                if self.pending_erase.borrow_mut().take().is_some() || reopen {
                    self.erase_failed(err(e));
                    return;
                }
                self.sync_next();
                self.choose_note.set_label(&err(e));
            }
            InstallMsg::Started(Ok(_)) => {
                self.starting.set(false);
                let f = self.on_erase_started.borrow().clone();
                if self.auto_start.replace(false)
                    && let Some(f) = f
                {
                    f();
                }
                self.ms.at(Some(0));
                self.ms.percent(None);
                self.step.set_label("");
                self.done.set_visible(false);
                self.stack.set_visible_child_name("install-progress");
            }
            InstallMsg::Started(Err(e)) if self.auto_start.replace(false) => {
                self.erase_failed(err(e));
            }
            InstallMsg::Started(Err(e)) => {
                self.starting.set(false);
                self.sync_go();
                self.confirm_note.set_label(&err(e));
            }
        }
    }

    /// Erase: not while a start is asked, and only with the slide at its
    /// very end where there is one.
    fn sync_go(&self) {
        let slid = !self.slide.get_visible() || self.slide.value() >= 100.0;
        self.go.set_sensitive(slid && !self.starting.get());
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
        // A yes on the delete screens is for the disk they named: another
        // disk under that name, or something else on it, needs its own.
        {
            let old = self.disks.borrow();
            let same = |name: &String| {
                let of = |l: &[Disk]| l.iter().find(|d| d.name == *name).cloned();
                matches!((of(&old), of(disks)), (Some(a), Some(b))
                    if a.plugged == b.plugged && a.model == b.model && a.size_bytes == b.size_bytes && a.contents == b.contents)
            };
            self.agreed.borrow_mut().retain(same);
        }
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
        let before = self.disks.replace(disks.to_vec());
        self.cards_on.set(disks.iter().any(|d| !d.offers.is_null()));
        let two = disk_cards::stick_has_two(disks);
        self.two.set_visible(two);
        if !two {
            self.two.set_active(false);
        }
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
        // "Add a second hard disk?" stands on the first one: kept over a
        // Refresh while it is the same disk, else it is picked again.
        if cards && self.view.get() == View::Second {
            match disk_cards::still_there(&before, disks, prev.data.first()) {
                Some(first) => {
                    let mut ch = self.choice.borrow_mut();
                    ch.data = vec![first];
                    ch.delete_os = prev.delete_os;
                    ch.destroy = prev.destroy;
                }
                None => self.view.set(View::Photos),
            }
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
        if self.keep_running.get() && !new_data {
            let none = self.data_checks.borrow().is_empty();
            if !none && self.cards_on.get() {
                // The bar under the cards already says what to press.
                self.on_system.set("");
                return;
            }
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
        match why {
            Some(why) => {
                let short = text(
                    &self.texts,
                    "install.on_system",
                    "Your photos will be kept on the system disk.",
                );
                // Not `say`: this stands there from the start, so the page
                // must not open scrolled down to it.
                self.on_system.kind("warn");
                self.on_system.set(&short);
                self.on_system_help.set(&why, &format!("{short} {why}"));
            }
            None => self.on_system.set(""),
        }
    }

    fn show_plan(self: &Rc<Self>, p: &Plan) {
        let t = &self.texts;
        *self.token.borrow_mut() = p.confirm_token.clone();
        // First start with nothing erased (this disk, or an old archive):
        // no erase to confirm.
        if self.mode.get() == Mode::FirstStart && p.erases.is_empty() {
            self.shown.borrow_mut().clear();
            if self.pre.get() {
                self.sync_next();
                self.first_picked(false);
            } else {
                let pick = self.disks_pick(Vec::new(), p.confirm_token.clone(), false, false);
                self.start_first(&pick);
            }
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
                "Everything is kept once. If a disk breaks, what is on it is lost. Keep a backup.",
            ),
        };
        if p.archive_later {
            self.summary.set_label(&text(
                t,
                "install.later",
                "After the restart you choose where your photos are kept: on this disk or on other disks.",
            ));
        } else {
            self.summary.set_label(&format!(
                "{}: {}\n{protection}",
                text(t, "install.space", "Space for photos"),
                p.usable
            ));
        }
        // Files on a disk: the strong warning and the slide. Blank disks:
        // the button alone. Picked before the setup's last questions, the
        // slide waits for the "Ready to set up" page (its only confirm).
        let strong = p.strong_warning;
        self.holds_files.set(strong);
        let later =
            matches!(self.mode.get(), Mode::FirstStart | Mode::SetupPhotos) && self.pre.get();
        let slide_here = strong && !later;
        self.warning.root.set_visible(strong);
        self.slide.set_visible(slide_here);
        self.slide_hint.set_visible(slide_here);
        self.slide.set_value(0.0);
        if slide_here {
            // Held Enter must reach the slide (a single press does
            // nothing there). After the page is on the screen.
            let slide = self.slide.clone();
            gtk4::glib::idle_add_local_once(move || {
                slide.grab_focus();
            });
        }
        self.sync_go();
        self.confirm_note.set_label("");
        self.sync_next();
        // Everything the plan deletes was agreed to on the cards: on to the
        // next question, as in the demo. Nothing is sent before "Ready to
        // set up".
        if later
            && self.cards_on.get()
            && install::plan_was_agreed(p, &self.disks.borrow(), &self.agreed.borrow())
        {
            *self.after_scenario.borrow_mut() = Some(After::First);
            self.show_view(View::Scenario);
            return;
        }
        // Keeping the stick installs nothing: the button says what it does.
        style::set_button_text(
            &self.go,
            &if self.mode.get() == Mode::SetupPhotos
                || (self.mode.get() == Mode::FirstStart && self.pre.get())
            {
                // Setup v3: erased on the loading page, after the last
                // question (encrypt or keep open).
                text(t, "install.go.v3", "Continue")
            } else if self.mode.get() == Mode::FirstStart && self.pre.get() {
                // Erased right after the next questions (ADR 0032).
                text(t, "install.go.first", "Erase and continue")
            } else if self.choice.borrow().system.is_none() {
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
        // Before the first percent the disk is being prepared.
        // Nothing chosen here: the screen restarted while alpd installs.
        let installs = j.installs.unwrap_or_else(|| {
            let c = self.choice.borrow();
            c.system.is_some() || c.data.is_empty()
        });
        self.ms.show_row(1, installs);
        self.ms
            .percent((j.percent > 0 && j.result.is_none()).then_some(j.percent));
        self.ms.at(match j.result.as_deref() {
            None => Some(usize::from(j.percent > 0) * if installs { 1 } else { 2 }),
            Some("ok") => Some(4),
            Some(_) => None,
        });
        match j.result.as_deref() {
            None => {
                self.step.set_label("");
                self.done.set_visible(false);
            }
            // Kept on the stick (the pool): the setup's pool page follows
            // by itself; nothing to restart.
            Some("ok") if !installs => {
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
            delete_os: vec!["nvme0n1".into()],
            ..Choice::default()
        };
        assert_eq!(
            c.json(),
            json!({"system": "nvme0n1", "data": [], "delete_os": ["nvme0n1"]})
        );
        // Each delete goes only with a disk that is in the plan.
        let c = Choice {
            system: Some("sda".into()),
            data: vec!["sdb".into(), "sdc".into()],
            delete_os: vec!["sdc".into(), "sdx".into()],
            destroy: vec!["sda".into(), "sdb".into(), "sdy".into()],
            ..Choice::default()
        };
        assert_eq!(c.json()["delete_os"], json!(["sdc"]));
        assert_eq!(c.json()["destroy_archive"], json!(["sda", "sdb"]));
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
