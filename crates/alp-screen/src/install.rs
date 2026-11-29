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
//! - An old ALP-OS archive disk (plan `0.2.8-reopen-archive.md`) can be
//!   ticked to open it again with the 15 recovery words at the first start.
//!   It is never erased; it cannot be mixed with new archive disks.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc;

use alp_screen::api::{ApiError, Client};
use alp_screen::i18n::Texts;
use alp_screen::model::install::{self, Disk, Job, Plan};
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
}

impl Choice {
    fn json(&self) -> Value {
        let mut v = match &self.system {
            Some(s) => json!({"system": s, "data": self.data}),
            None => json!({"system": null, "keep_running": true, "data": self.data}),
        };
        if !self.reopen.is_empty() {
            v["reopen"] = json!(self.reopen);
        }
        v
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
}

pub struct InstallUi {
    /// Back from the choose page during the first setup (wired in
    /// main.rs: the Network step); from Settings it goes home.
    pub back: RefCell<Option<Box<dyn Fn()>>>,
    /// "Keep running from this USB stick" in the setup's place step (wired
    /// in main.rs: on to the protect page; nothing is installed or erased).
    pub on_keep: RefCell<Option<Box<dyn Fn()>>>,
    /// Back from the pool's disk list to the Where page (main.rs).
    pub back_pool: RefCell<Option<Box<dyn Fn()>>>,
    mode: std::cell::Cell<Mode>,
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
    reopen_checks: RefCell<Vec<(adw::ActionRow, gtk4::CheckButton)>>,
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
) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .build();
    let (icon, tone, title) = head;
    let top = gtk4::Box::builder()
        .spacing(style::px(14))
        .css_classes(["window-title"])
        .build();
    top.append(&style::chip(icon, tone, 24));
    top.append(&style::text(title, &["title-2"], false));
    b.append(&top);
    page.set_vexpand(true);
    b.append(page);
    let bar = gtk4::Box::builder()
        .spacing(style::px(12))
        .css_classes(["footer-bar"])
        .build();
    let fill = gtk4::Box::builder().hexpand(true).build();
    bar.append(&fill);
    for w in buttons {
        bar.append(*w);
    }
    b.append(&bar);
    // In a light window over the wallpaper, buttons along its bottom.
    let outer = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .build();
    outer.append(&style::window(&b, 820));
    outer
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
            "emblem-ok-symbolic",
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
        let system_group = adw::PreferencesGroup::builder()
            .title(text(t, "install.system.title", "Where should ALP-OS live?"))
            .description(text(
                t,
                "install.system.sub",
                "The chosen disk is erased. Grey disks are never touched.",
            ))
            .build();
        let data_group = adw::PreferencesGroup::builder()
            .title(text(t, "install.data.title", "Disks for the archive"))
            .description(text(
                t,
                "install.data.sub",
                "Optional. Two or more disks keep every photo twice.",
            ))
            .build();
        let reopen_group = adw::PreferencesGroup::builder()
            .title(text(t, "install.reopen.title", "Archives from before"))
            .description(text(
                t,
                "install.reopen.sub",
                "Tick a disk to open it again with your 15 recovery words after the restart. It is never erased.",
            ))
            .visible(false)
            .build();
        let on_system = style::Note::new("warn", "");
        let on_system_help = style::Help::new("", "");
        on_system.root.append(&on_system_help.button);
        let note_group = adw::PreferencesGroup::new();
        note_group.add(&on_system.root);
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
            &text(t, "common.next", "Next"),
            &["suggested-action", "pill"],
        );
        next.set_sensitive(false);
        let choose_box = page_with(
            (
                "drive-harddisk-symbolic",
                Tone::Teal,
                &text(t, "install.open", "Install ALP-OS"),
            ),
            &choose,
            &[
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
        let back = style::button(
            "go-previous-symbolic",
            &text(t, "common.back", "Back"),
            &["pill"],
        );
        let go = style::button(
            "edit-delete-symbolic",
            &text(t, "install.go", "Erase and install"),
            &["destructive-action", "pill"],
        );
        go.set_sensitive(false);
        let confirm_box = page_with(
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
        let progress = style::scroll(&style::panel(
            &[
                style::hero("drive-harddisk-symbolic", Tone::Teal).upcast_ref(),
                style::text(
                    &text(t, "install.progress.title", "Installing ALP-OS"),
                    &["title-1"],
                    true,
                )
                .upcast_ref(),
                bar.upcast_ref(),
                step.upcast_ref(),
                done.upcast_ref(),
            ],
            600,
        ));
        stack.add_named(&choose_box, Some("install"));
        stack.add_named(&confirm_box, Some("install-confirm"));
        stack.add_named(&progress, Some("install-progress"));

        let ui = Rc::new(InstallUi {
            back: RefCell::new(None),
            on_keep: RefCell::new(None),
            back_pool: RefCell::new(None),
            mode: std::cell::Cell::new(Mode::Settings),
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
            bar,
            step,
            done: done.clone(),
        });

        {
            let u = ui.clone();
            cancel.connect_clicked(move |_| {
                let back = match u.mode.get() {
                    Mode::Setup => u.back.borrow(),
                    Mode::Pool => u.back_pool.borrow(),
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
            next.connect_clicked(move |b| {
                // Keeping the stick in the setup: nothing to plan or erase.
                if u.mode.get() == Mode::Setup && u.keep_running.get() {
                    if let Some(f) = u.on_keep.borrow().as_ref() {
                        f();
                    }
                    return;
                }
                b.set_sensitive(false);
                u.choose_note.set_label("");
                let body = u.choice.borrow().json();
                u.call(move |c| InstallMsg::Plan(c.post("live/install/plan", &body)));
            });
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
                b.set_sensitive(false);
                u.confirm_note.set_label("");
                let mut body = u.choice.borrow().json();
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
                    let c = u.client.clone();
                    std::thread::spawn(move || {
                        let _ = c.post("live/power/off", &json!({"restart": true}));
                    });
                } else {
                    u.load();
                }
            });
        }
        ui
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
        style::set_button_text(&self.cancel, &text(&self.texts, "common.cancel", "Cancel"));
        self.load();
    }

    /// Opens the disk list as the setup's place step (Back: the Network step).
    pub fn open_setup(self: &Rc<Self>) {
        self.mode.set(Mode::Setup);
        self.cancel
            .set_label(&text(&self.texts, "common.back", "Back"));
        self.load();
    }

    /// Opens the disk list for a protected pool from the Where page: the
    /// stick is kept, only archive disks are chosen (Back: the Where page).
    pub fn open_pool(self: &Rc<Self>) {
        self.mode.set(Mode::Pool);
        self.cancel
            .set_label(&text(&self.texts, "common.back", "Back"));
        self.load();
    }

    /// The disk list, fresh from alpd (the mode stays).
    fn load(self: &Rc<Self>) {
        self.choose_note.set_label("");
        self.next.set_sensitive(false);
        self.stack.set_visible_child_name("install");
        self.call(|c| InstallMsg::Disks(c.get("live/install/disks")));
    }

    pub fn handle(self: &Rc<Self>, m: InstallMsg) {
        let err = |e: ApiError| self.texts.err(&e.key, &e.message);
        match m {
            InstallMsg::Disks(Ok(w)) => self.show_disks(&install::disks(&w)),
            // Still offer "Keep running from this USB stick" when the list
            // cannot be read (laptop report 0.2.81: an empty page).
            InstallMsg::Disks(Err(e)) => {
                self.show_disks(&[]);
                self.choose_note.set_label(&err(e));
            }
            InstallMsg::Plan(Ok(w)) => self.show_plan(&install::plan(&w)),
            InstallMsg::Plan(Err(e)) => {
                self.next.set_sensitive(true);
                self.choose_note.set_label(&err(e));
            }
            InstallMsg::Started(Ok(_)) => {
                self.bar.set_fraction(0.0);
                self.done.set_visible(false);
                self.stack.set_visible_child_name("install-progress");
            }
            InstallMsg::Started(Err(e)) => {
                self.go.set_sensitive(true);
                self.confirm_note.set_label(&err(e));
            }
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
        *self.choice.borrow_mut() = Choice::default();
        self.data_checks.borrow_mut().clear();
        self.reopen_checks.borrow_mut().clear();
        self.keep_running.set(false);
        self.data_group.set_visible(true);
        *self.disks.borrow_mut() = disks.to_vec();
        let t = &self.texts;
        let mut rows = self.rows.borrow_mut();
        let mut first: Option<gtk4::CheckButton> = None;
        let subtitle = |d: &Disk| {
            let mut s = d.size.clone();
            if !d.contents.is_empty() {
                s += &format!(
                    " · {}: {}",
                    text(t, "install.has", "Has"),
                    d.contents.join(", ")
                );
            }
            s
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
                    Some((key, en)) => text(t, &format!("install.reason.{key}"), en),
                    None => subtitle(d),
                })
                .build();
            badge(&row, d);
            row.add_prefix(&disk_icon(d.usb));
            if d.can_be_system {
                let c = radio(&row, &first);
                first.get_or_insert(c.clone());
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
        // In the setup, say what comes next right on the row (UX review
        // 0.2.86: the reason under the list was off screen).
        let keep_sub = if self.mode.get() == Mode::Setup {
            text(
                t,
                "install.keep.next",
                "Nothing is installed or erased. The stick must stay plugged in. After your password, you choose the disk for your photos.",
            )
        } else {
            text(
                t,
                "install.keep.sub",
                "Nothing is installed on this computer. The stick must stay plugged in.",
            )
        };
        let keep = adw::ActionRow::builder()
            .title(text(t, "install.keep", "Keep running from this USB stick"))
            .subtitle(keep_sub)
            .subtitle_lines(0)
            .build();
        keep.add_prefix(&style::chip("media-removable-symbolic", Tone::Blue, 20));
        let c = radio(&keep, &first);
        let u = self.clone();
        c.connect_toggled(move |c| {
            if c.is_active() {
                u.pick_system(None);
            }
        });
        self.system_group.add(&keep);
        rows.push(keep);
        // The pool from the Where page: the stick is kept, no other choice.
        let pool = self.mode.get() == Mode::Pool;
        self.system_group.set_visible(!pool);
        if pool {
            c.set_active(true);
        }
        // No disk at all: say so, and that a missing driver may be why
        // (owner, 2026-11-26: tell the person when the computer is not
        // supported, instead of an empty list).
        if disks.is_empty() {
            self.choose_note.set_label(&text(
                t,
                "install.no_disks",
                "No disks were found in this computer, and ALP-OS needs one for your photos. Plug in a USB disk, then press Back and Continue to look again. If this computer has a disk inside, ALP-OS may not support it yet.",
            ));
        }

        // Old archives: open again with the recovery words, or leave alone.
        let old: Vec<&Disk> = disks.iter().filter(|d| d.reopenable).collect();
        self.reopen_group.set_visible(!old.is_empty() && !pool);
        for d in old {
            let row = adw::ActionRow::builder()
                .title(title(d))
                .subtitle(format!(
                    "{} · {}",
                    d.size,
                    text(
                        t,
                        "install.reopen.row",
                        "ALP-OS archive: can be opened again"
                    )
                ))
                .build();
            let c = gtk4::CheckButton::new();
            badge(&row, d);
            row.add_prefix(&style::chip("drive-harddisk-symbolic", Tone::Ok, 20));
            row.add_prefix(&c);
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
            });
            self.data_group.add(&row);
            self.data_checks
                .borrow_mut()
                .push((d.name.clone(), row.clone(), c));
            rows.push(row);
        }
        if pool {
            self.sync_rows();
        }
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
        self.keep_running.set(system.is_none());
        self.choice.borrow_mut().system = system;
        self.next.set_sensitive(true);
        // Keeping the stick in the setup: its archive is chosen after the
        // password (the Where page), not here (owner 2026-11-29).
        let later = self.mode.get() == Mode::Setup && self.keep_running.get();
        self.data_group.set_visible(!later);
        if later {
            for (_, _, check) in self.data_checks.borrow().iter() {
                check.set_active(false);
            }
        }
        self.sync_rows();
    }

    /// Which rows can be ticked now: an old archive opened again and new
    /// archive disks do not mix; the system disk is never an archive disk.
    fn sync_rows(&self) {
        let Ok(ch) = self.choice.try_borrow() else {
            return;
        };
        let (reopening, new_data) = (!ch.reopen.is_empty(), !ch.data.is_empty());
        for (name, row, _) in self.data_checks.borrow().iter() {
            row.set_sensitive(!reopening && ch.system.as_deref() != Some(name.as_str()));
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
        if self.mode.get() == Mode::Setup && self.keep_running.get() {
            self.next.set_sensitive(true);
            self.on_system.set("");
            return;
        }
        // Keeping the stick needs a disk for the archive (the installer
        // refuses without one): say so before Next, not after.
        if self.keep_running.get() && !new_data {
            self.next.set_sensitive(false);
            let none = self.data_checks.borrow().is_empty();
            self.on_system.say(
                "",
                &if none {
                    text(
                        &self.texts,
                        "install.keep.no_disk",
                        "To keep running from this USB stick, ALP-OS needs a second disk for your photos. Plug in a USB disk, then press Back and Continue to look again.",
                    )
                } else {
                    text(
                        &self.texts,
                        "install.keep.pick",
                        "Tick a disk below for your photos.",
                    )
                },
            );
            return;
        }
        if self.keep_running.get() {
            self.next.set_sensitive(true);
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

    fn show_plan(&self, p: &Plan) {
        let t = &self.texts;
        *self.token.borrow_mut() = p.confirm_token.clone();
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
                    "Opened with your 15 recovery words after the restart",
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
                "No protection against a broken disk. Keep a backup.",
            ),
        };
        self.summary.set_label(&format!(
            "{}: {}\n{protection}",
            text(t, "install.space", "Space for photos"),
            p.usable
        ));
        // Files on a disk: the strong warning and the slide. Blank disks:
        // the button alone.
        let strong = p.strong_warning;
        self.warning.root.set_visible(strong);
        self.slide.set_visible(strong);
        self.slide_hint.set_visible(strong);
        self.slide.set_value(0.0);
        self.go.set_sensitive(!strong);
        self.confirm_note.set_label("");
        self.next.set_sensitive(true);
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
                    "ALP-OS is installed. Remove the USB stick, then restart.",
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
    fn choice_to_alpd() {
        let c = Choice {
            system: Some("sda".into()),
            data: vec!["sdb".into()],
            ..Choice::default()
        };
        assert_eq!(c.json(), json!({"system": "sda", "data": ["sdb"]}));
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
}
