// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Advanced (0.2.7): behind the password for 10 minutes (no
//! question when the archive has no password), then Disks, Files on other
//! disks, the Terminal and "Delete everything and start over".
//!
//! - Terminal (installed system, feature `user_shell`, ADR 0047): a
//!   terminal window over the screen as the limited user, only while the
//!   archive is open; the password goes to alpd every time (termwin.rs).
//!   The same window carries the maintenance terminal (Ctrl+Alt+Shift+T).
//! - Terminal (older alpd, feature `terminal`): the password goes to alpd
//!   every time; alpd answers a
//!   one-time address on the terminal's own local port. That address is
//!   the session's only secret: it is held in this function's closure and
//!   handed to the locked viewer, never kept in a field, a message or a
//!   log. The viewer is the web window process (`alp-screen --web
//!   terminal`, webproc.rs; the address goes on its stdin): a WebKit fault
//!   ends only that window, never the screen (field report 0.2.86).
//!   Leaving the page ends the session (alpd also ends it on lock and
//!   after a quiet time).
//! - Start over: password, then (when there is an archive to erase) the
//!   question whether to erase it too, "Keep" being the default (owner
//!   decision 2026-12-21), two warnings with a button, then the slide, then
//!   a progress page that follows the `reset` job; when it is done, alpd
//!   restarts the computer and setup starts after the restart.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use alp_screen::api::{ApiError, Client};
use alp_screen::restartplan;
use alp_screen::secret_view::{Phase, secret_view};
use alp_screen::set::{self, Account, ArchiveDisk};
use alp_screen::termwindow::{self, Kind as TermKind};
use alp_screen::webview::{Ended, Kind};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::dialogs::{self, Confirm, Ctx, Danger};
use crate::disks::DisksUi;
use alp_screen::delete_wizard::{Choice, State, Way, Wizard, about_time};

use crate::files::FilesUi;
use crate::messages::card_page::CardRows;
use crate::setup::text;
use crate::style::{self, Tone};
use crate::termwin::TermWin;

/// How long the password for Advanced holds.
const GATE: Duration = Duration::from_secs(10 * 60);

struct ResetRun {
    /// The archive is erased too. `None`: not asked on this screen.
    erase: Option<bool>,
    /// The archive is written over: hours, not a minute.
    safe: bool,
    /// How long it takes.
    sub: gtk4::Label,
    bar: gtk4::ProgressBar,
    line: gtk4::Label,
    end: gtk4::Box,
    fin: Cell<bool>,
    last: RefCell<String>,
}

/// Settings > Advanced > Scheduled restart (ADR 0053): plain rows; a new
/// design comes later.
struct Reboot {
    every: adw::ComboRow,
    weekday: adw::ComboRow,
    day: adw::SpinRow,
    date: adw::EntryRow,
    hour: adw::SpinRow,
    minute: adw::SpinRow,
    save: gtk4::Button,
    /// alpd's last answer: the rows are filled again only when it changes,
    /// so a change being made is not undone by the next state read.
    seen: RefCell<String>,
    /// What "Save" sent: rows changed since then keep the change.
    sent: RefCell<Option<Value>>,
}

impl Reboot {
    fn plan(&self) -> restartplan::Plan {
        restartplan::Plan {
            kind: self.every.selected() as usize,
            hour: self.hour.value() as u32,
            minute: self.minute.value() as u32,
            weekday: self.weekday.selected() as usize,
            day: self.day.value() as u32,
            date: self.date.text().to_string(),
        }
    }

    fn show_rows(&self) {
        let (wd, day, date, time) = self.plan().rows();
        self.weekday.set_visible(wd);
        self.day.set_visible(day);
        self.date.set_visible(date);
        self.hour.set_visible(time);
        self.minute.set_visible(time);
    }

    fn fill(&self, w: &Value) {
        let key = w["prefs"]["reboot_schedule"].to_string();
        if *self.seen.borrow() == key {
            return;
        }
        *self.seen.borrow_mut() = key;
        if self.sent.take().is_some_and(|s| s != self.plan().body()) {
            return;
        }
        let p = restartplan::Plan::from_state(w);
        self.every.set_selected(p.kind as u32);
        self.weekday.set_selected(p.weekday as u32);
        self.day.set_value(f64::from(p.day));
        self.date.set_text(&p.date);
        self.hour.set_value(f64::from(p.hour));
        self.minute.set_value(f64::from(p.minute));
        self.show_rows();
    }
}

/// An open terminal: its window and when it started.
struct Term {
    child: crate::webproc::WebChild,
    started: Instant,
    seen_on: Cell<bool>,
}

pub struct AdvancedUi {
    ctx: Ctx,
    pub page: adw::PreferencesPage,
    /// Settings > Gallery (owner, 2026-12-24): everything about the gallery
    /// that he did not place in Advanced: smart search, people in photos and
    /// the recycle bin. Not behind the password; what erases asks for it.
    pub gallery: adw::PreferencesPage,
    files_row: adw::ActionRow,
    fileman_row: adw::ActionRow,
    term_row: adw::ActionRow,
    secret_row: adw::ActionRow,
    /// Demo 0.31: the recycle bin.
    trash_row: adw::ActionRow,
    /// Demo 0.32: "Delete everything" (Destroy archive), only while
    /// there is an archive to erase.
    destroy_row: adw::ActionRow,
    /// Settings > Advanced > Drivers and its rows, rebuilt when the state's
    /// list changes.
    drivers: adw::PreferencesGroup,
    card: Rc<CardRows>,
    driver_rows: RefCell<Vec<adw::ActionRow>>,
    drivers_seen: RefCell<String>,
    /// "Allow the Immich app": on while the phone connection is not strict.
    immich_app: adw::SwitchRow,
    /// Turning it off is on its way: a state read meanwhile leaves it alone.
    immich_busy: Cell<bool>,
    /// The driver last asked for here (its PCI id): the job's words are its.
    driver_asked: RefCell<Option<String>>,
    /// The switch is being set from the state, not by the person.
    quiet: Cell<bool>,
    until: Cell<Option<Instant>>,
    protected: Cell<bool>,
    place: RefCell<String>,
    state: RefCell<Value>,
    disks: Rc<DisksUi>,
    files: Rc<FilesUi>,
    reset: RefCell<Option<Rc<ResetRun>>>,
    /// The reset asked here: is the archive erased, and the safe way.
    asked: Cell<(Option<bool>, bool)>,
    term: RefCell<Option<Rc<Term>>>,
    term_answer: RefCell<String>,
    /// The terminal windows over the screen (ADR 0047).
    admin_win: Rc<TermWin>,
    user_win: Rc<TermWin>,
    reboot: Rc<Reboot>,
    /// Settings > Gallery > People in photos; kept here so the page lives on.
    people: Rc<crate::people_page::PeoplePage>,
    /// Settings > Gallery > Smart search; kept here like the People row.
    search: Rc<crate::search_page::SmartSearchRow>,
}

fn esc(s: &str) -> String {
    glib::markup_escape_text(s).to_string()
}

impl AdvancedUi {
    /// The Disks page (Check, Eject), also from Settings > Backup disk and
    /// the Home tile: behind the same password gate as Advanced.
    pub fn open_disks(self: &Rc<Self>, parent: &impl IsA<gtk4::Widget>) {
        let me = self.clone();
        self.ask(parent, move || me.disks.open(None));
    }

    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let page = adw::PreferencesPage::new();
        page.set_vexpand(true);
        let back = {
            let c = ctx.clone();
            move || c.back_to("advanced")
        };
        let disks = DisksUi::new(ctx, back.clone());
        let files = FilesUi::new(ctx, back);

        let row = |title: &str, sub: &str, icon: &str, tone: Tone| {
            let r = crate::icon_row(title, icon, tone);
            r.set_subtitle(&esc(sub));
            r
        };
        let open = |label: String| {
            let b = gtk4::Button::with_label(&label);
            b.set_valign(gtk4::Align::Center);
            b
        };
        // The groups of demo 0.28: phones, disks and archive,
        // system, reset and delete.
        let group = |key: &str| adw::PreferencesGroup::builder().title(ctx.t(key)).build();
        let phones_group = group("adv.g.phones");
        page.add(&phones_group);
        // The graphics card for smart search (ADR 0060).
        let card = CardRows::new(ctx);
        page.add(&card.group);
        let tools = group("adv.g.disks");
        let system = group("adv.g.system");
        let disks_row = row(
            &ctx.t("set.disks"),
            &ctx.t("set.disks.d"),
            "drive-harddisk-symbolic",
            Tone::Blue,
        );
        let disks_btn = open(ctx.t("set.open"));
        disks_row.add_suffix(&disks_btn);
        let files_row = row(
            &ctx.t("set.files"),
            &ctx.t("set.files.d"),
            "folder-symbolic",
            Tone::Blue,
        );
        let files_btn = open(ctx.t("set.open"));
        files_row.add_suffix(&files_btn);
        let term_row = row(
            &ctx.t("set.term"),
            &ctx.t("set.term.d"),
            "utilities-terminal-symbolic",
            Tone::Grey,
        );
        style::row_more(&term_row);
        let term_btn = open(ctx.t("set.open"));
        term_row.add_suffix(&term_btn);
        let fileman_row = crate::fileman::settings_row(ctx, open(ctx.t("set.open")));
        fileman_row.set_visible(false);
        files_row.set_visible(false);
        term_row.set_visible(false);
        tools.add(&disks_row);
        tools.add(&files_row);
        tools.add(&fileman_row);
        system.add(&term_row);
        // The activity log (0.2.88 messages): every message, also the cleared ones.
        let log_row = row(
            &ctx.t("adv.log"),
            &ctx.t("adv.log.d"),
            "document-open-recent-symbolic",
            Tone::Grey,
        );
        let log_btn = open(ctx.t("set.open"));
        let tx = ctx.tx.clone();
        log_btn.connect_clicked(move |_| {
            let _ = tx.send(crate::Msg::OpenLog);
        });
        log_row.add_suffix(&log_btn);
        log_row.set_activatable_widget(Some(&log_btn));
        system.add(&log_row);
        // Behind the screen (owner, 2026-12-25): to photograph a fault.
        let sys_row = row(
            &ctx.t("syslog.title"),
            &ctx.t("syslog.d"),
            "alp:chip",
            Tone::Grey,
        );
        let sys_btn = open(ctx.t("set.open"));
        let tx = ctx.tx.clone();
        sys_btn.connect_clicked(move |_| {
            let _ = tx.send(crate::Msg::OpenSysLog);
        });
        sys_row.add_suffix(&sys_btn);
        sys_row.set_activatable_widget(Some(&sys_btn));
        system.add(&sys_row);
        page.add(&tools);
        page.add(&system);

        // Phones (owner 2026-12-12): the stock Immich app is allowed by
        // default until the ALPArchive app ships; then the default turns
        // off. Turning it on weakens protection: password, warning, slide.
        // Turning it off is at once.
        let immich_app = adw::SwitchRow::builder()
            .title(text(&ctx.texts, "set.immichapp", "Allow the Immich app"))
            .subtitle(esc(&text(&ctx.texts,
                "set.immichapp.d",
                "Back up with the Immich phone app directly, while the ALP-Archive app is not out yet.",
            )))
            .build();
        immich_app.add_prefix(&style::chip("phone-symbolic", Tone::Violet, 20));
        let risk = text(
            &ctx.texts,
            "set.immichapp.help",
            "With this on, a phone that knows the address and a password from this screen can back up without being approved on this screen, and the connection is less protected on your home network. Turn it off once every phone uses the ALP-Archive app.",
        );
        let risk = match ctx.texts.get("set.immichapp.d.more") {
            Some(more) => format!("{more}\n\n{risk}"),
            None => risk,
        };
        style::help_suffix(&immich_app, &style::Help::new(&risk, &risk));
        phones_group.add(&immich_app);
        let gallery = adw::PreferencesPage::new();
        gallery.set_vexpand(true);
        let gallery_group = adw::PreferencesGroup::new();
        gallery.add(&gallery_group);
        // Smart search (ADR 0056, docs/plans/0.3-smart-search.md part 3):
        // the row hides itself where the computer cannot run it; it is
        // also hidden where the image has no alp-ml (feature `smart_search`).
        let search = crate::search_page::SmartSearchRow::new(ctx);
        search.add_to(&gallery_group);
        // People in photos (ADR 0052, docs/plans/0.3-faces-screens.md):
        // shown only where the image has face recognition (feature `faces`).
        let people = crate::people_page::PeoplePage::new(ctx, {
            let c = ctx.clone();
            move || c.back_to("gallery")
        });
        people.row().set_visible(false);
        gallery_group.add(people.row());
        // Demo 0.31: the recycle bin keeps deleted photos 160 days; emptying
        // it sooner takes three screens and the password.
        let trash_row = row(
            &ctx.t("trash.title"),
            &ctx.t("trash.d"),
            "user-trash-symbolic",
            Tone::Bad,
        );
        style::row_more(&trash_row);
        let trash_btn = style::button("alp:trash", &ctx.t("trash.empty"), &["destructive-action"]);
        trash_btn.set_valign(gtk4::Align::Center);
        trash_row.add_suffix(&trash_btn);
        trash_row.set_sensitive(false);
        gallery_group.add(&trash_row);

        // Scheduled restart (owner 2026-12-21, ADR 0053).
        let reboot = {
            let t = |k: &str| ctx.t(k);
            let g = adw::PreferencesGroup::builder()
                .title(t("set.reboot"))
                .description(t("set.reboot.d"))
                .build();
            let help = style::Help::new(&t("set.reboot.help"), &t("set.reboot.help"));
            help.button.set_label("i");
            g.set_header_suffix(Some(&help.button));
            let list = |keys: &[&str]| {
                let l = gtk4::StringList::new(&[]);
                for k in keys {
                    l.append(&t(k));
                }
                l
            };
            let every = adw::ComboRow::builder()
                .title(t("set.reboot.every"))
                .model(&list(&restartplan::KINDS.map(|k| match k {
                    "day" => "set.reboot.every.day",
                    "week" => "set.reboot.every.week",
                    "month" => "set.reboot.every.month",
                    "once" => "set.reboot.every.once",
                    _ => "set.reboot.every.off",
                })))
                .build();
            crate::style::as_select(&every);
            every.add_prefix(&style::chip("view-refresh-symbolic", Tone::Teal, 20));
            let weekday = adw::ComboRow::builder()
                .title(t("set.reboot.weekday"))
                .model(&list(&restartplan::WEEKDAYS.map(|d| match d {
                    "mon" => "set.reboot.wd.mon",
                    "tue" => "set.reboot.wd.tue",
                    "wed" => "set.reboot.wd.wed",
                    "thu" => "set.reboot.wd.thu",
                    "fri" => "set.reboot.wd.fri",
                    "sat" => "set.reboot.wd.sat",
                    _ => "set.reboot.wd.sun",
                })))
                .build();
            crate::style::as_select(&weekday);
            let spin = |title: &str, lo: f64, hi: f64| {
                adw::SpinRow::builder()
                    .title(title)
                    .adjustment(&gtk4::Adjustment::new(lo, lo, hi, 1.0, 5.0, 0.0))
                    .numeric(true)
                    .wrap(true)
                    .build()
            };
            let day = spin(&t("set.reboot.day"), 1.0, 28.0);
            let date = adw::EntryRow::builder().title(t("set.reboot.date")).build();
            let hour = spin(&t("set.reboot.hour"), 0.0, 23.0);
            let minute = spin(&t("set.reboot.minute"), 0.0, 59.0);
            let save = style::button("document-save-symbolic", &t("set.reboot.save"), &[]);
            save.set_halign(gtk4::Align::End);
            save.set_margin_top(8);
            for r in [&every, &weekday] {
                g.add(r);
            }
            g.add(&day);
            g.add(&date);
            g.add(&hour);
            g.add(&minute);
            g.add(&save);
            as_card(&g, "view-refresh-symbolic", Tone::Teal, false);
            page.add(&g);
            Rc::new(Reboot {
                every,
                weekday,
                day,
                date,
                hour,
                minute,
                save,
                seen: RefCell::new(String::new()),
                sent: RefCell::new(None),
            })
        };
        reboot.show_rows();
        {
            let r = reboot.clone();
            reboot.every.connect_selected_notify(move |_| r.show_rows());
        }
        {
            let (r, c) = (reboot.clone(), ctx.clone());
            reboot.save.connect_clicked(move |b| {
                b.set_sensitive(false);
                let (b, c2, r2) = (b.clone(), c.clone(), r.clone());
                let body = r.plan().body();
                *r.sent.borrow_mut() = Some(body.clone());
                c.post("live/prefs", json!({"reboot_schedule": body}), move |res| {
                    b.set_sensitive(true);
                    match res {
                        Ok(_) => {
                            c2.note.say("ok", &c2.t("set.reboot.saved"));
                            c2.refresh();
                        }
                        Err(e) => {
                            r2.sent.take();
                            c2.fail(&e);
                        }
                    }
                });
            });
        }

        // Drivers (ADR 0042): known Wi-Fi chips whose driver files the
        // computer downloads itself. Rows come from the state.
        let drivers = adw::PreferencesGroup::builder()
            .title(text(&ctx.texts, "drivers.title", "Drivers"))
            .visible(false)
            .build();
        page.add(&drivers);

        let danger_group = group("adv.g.reset");
        // Only while there is one (ADR 0057).
        let secret_row = row(
            &ctx.t("secret.delete"),
            &ctx.t("secret.delete.sub"),
            "edit-delete-symbolic",
            Tone::Bad,
        );
        let secret_btn = style::button(
            "go-next-symbolic",
            &ctx.t("secret.delete.btn"),
            &["destructive-action"],
        );
        secret_btn.set_valign(gtk4::Align::Center);
        secret_row.add_suffix(&secret_btn);
        secret_row.set_visible(false);
        danger_group.add(&secret_row);
        // Demo 0.32: "Reset ALP-OS" keeps the archive; "Delete everything"
        // (Destroy archive) erases it too. Both the same three screens.
        let reset_row = row(
            &ctx.t("adv.reset"),
            &ctx.t("adv.reset.d"),
            "view-refresh-symbolic",
            Tone::Warn,
        );
        let reset_btn = style::button(
            "view-refresh-symbolic",
            &ctx.t("adv.reset.btn"),
            &["adv-warn"],
        );
        reset_btn.set_valign(gtk4::Align::Center);
        reset_row.add_suffix(&reset_btn);
        danger_group.add(&reset_row);
        let destroy_row = row(
            &ctx.t("adv.destroy"),
            &ctx.t("adv.destroy.d"),
            "user-trash-symbolic",
            Tone::Bad,
        );
        let destroy_btn = style::button("alp:trash", &ctx.t("dm.destroy"), &["destructive-action"]);
        destroy_btn.set_valign(gtk4::Align::Center);
        destroy_row.add_suffix(&destroy_btn);
        destroy_row.set_visible(false);
        danger_group.add(&destroy_row);
        page.add(&danger_group);
        // Demo 0.29: one roomy card a topic, its heading inside.
        as_card(&phones_group, "phone-symbolic", Tone::Blue, false);
        as_card(&card.group, "video-display-symbolic", Tone::Blue, false);
        as_card(&tools, "drive-harddisk-symbolic", Tone::Orange, false);
        as_card(&system, "alp-settings-symbolic", Tone::Grey, false);
        as_card(&drivers, "network-wireless-symbolic", Tone::Ok, false);
        as_card(&danger_group, "view-refresh-symbolic", Tone::Bad, true);
        page.add_css_class("adv-page");

        let me = Rc::new(AdvancedUi {
            ctx: ctx.clone(),
            page,
            gallery,
            files_row,
            fileman_row,
            term_row,
            secret_row,
            trash_row,
            destroy_row,
            immich_app: immich_app.clone(),
            immich_busy: Cell::new(false),
            driver_asked: RefCell::new(None),
            drivers,
            card,
            driver_rows: RefCell::new(Vec::new()),
            drivers_seen: RefCell::new(String::new()),
            quiet: Cell::new(false),
            until: Cell::new(None),
            protected: Cell::new(true),
            place: RefCell::new(String::new()),
            state: RefCell::new(Value::Null),
            disks,
            files,
            reset: RefCell::new(None),
            asked: Cell::new((None, false)),
            term: RefCell::new(None),
            term_answer: RefCell::new("none".into()),
            admin_win: TermWin::new(ctx, TermKind::Admin),
            user_win: TermWin::new(ctx, TermKind::User),
            reboot,
            people,
            search,
        });
        // The maintenance terminal opened: the orange message stays until
        // the signed-in owner closes it (ADR 0035, ADR 0043).
        {
            let c = ctx.clone();
            me.admin_win.on_started(move || {
                let t = c.t("adminsh.opened");
                let id = format!("adminsh:{}", dialogs::now());
                let mut m = set::Msg::new(&id, set::Lv::Info, &t);
                m.key = Some("admin_shell.open".into());
                c.errs.borrow_mut().add(m, dialogs::now());
                let _ = c.tx.send(crate::Msg::ErrorsChanged);
            });
            let m = me.clone();
            me.user_win.on_started(move || {
                *m.term_answer.borrow_mut() = "ok".into();
            });
            let m = me.clone();
            me.user_win.on_error(move |e| {
                *m.term_answer.borrow_mut() = format!("error:{}", e.key);
                m.user_shell_refused(e);
            });
        }
        {
            let m = me.clone();
            disks_btn.connect_clicked(move |_| m.disks.open(None));
        }
        {
            let m = me.clone();
            files_btn.connect_clicked(move |_| {
                let w = m.state.borrow().clone();
                m.files.open(&w);
            });
        }
        {
            let m = me.clone();
            term_btn.connect_clicked(move |_| m.start_terminal());
        }
        {
            let m = me.clone();
            me.immich_app.connect_active_notify(move |row| {
                if !m.quiet.get() {
                    m.immich_app_changed(row.is_active());
                }
            });
        }
        {
            let m = me.clone();
            secret_btn.connect_clicked(move |_| m.secret_delete_ask());
        }
        {
            let m = me.clone();
            reset_btn.connect_clicked(move |_| {
                let m2 = m.clone();
                dialogs::ask_password(&m.ctx, &m.page, "reset.pw.title", move |pw| {
                    m2.reset_danger(Rc::new(pw), false, 1, None);
                });
            });
        }
        {
            let m = me.clone();
            destroy_btn.connect_clicked(move |_| {
                let m2 = m.clone();
                dialogs::ask_password(&m.ctx, &m.page, "reset.pw.title", move |pw| {
                    m2.destroy(Rc::new(pw));
                });
            });
        }
        {
            let m = me.clone();
            trash_btn.connect_clicked(move |_| m.trash_wizard());
            let m = me.clone();
            me.gallery.connect_map(move |_| {
                if m.trash_row.is_sensitive() {
                    m.load_trash_count();
                }
            });
        }
        {
            let m = me.clone();
            ctx.stack.connect_visible_child_notify(move |s| {
                if s.visible_child_name().as_deref() != Some("terminal") {
                    m.end_terminal();
                }
                if s.visible_child_name().as_deref() != Some("files") {
                    m.files.close();
                }
            });
        }
        me
    }

    // ------------------------------------------------------------- the gate

    /// True while the password for Advanced still holds (or none is set).
    pub fn is_open(&self) -> bool {
        !self.protected.get() || self.until.get().is_some_and(|t| Instant::now() < t)
    }

    /// Keeps the gate open for another 10 minutes (the person is here).
    pub fn extend(&self) {
        self.until.set(Some(Instant::now() + GATE));
    }

    pub fn close_gate(&self) {
        self.until.set(None);
    }

    /// Asks for the password (unless the gate is open); `then` runs when
    /// Advanced may be shown.
    pub fn ask(self: &Rc<Self>, parent: &impl IsA<gtk4::Widget>, then: impl Fn() + 'static) {
        if self.is_open() {
            self.extend();
            then();
            return;
        }
        let me = self.clone();
        dialogs::ask_password(&self.ctx, parent, "confirm.advanced", move |_pw| {
            me.extend();
            then();
        });
    }

    /// Follows the state: the rows that need a feature, the archive place,
    /// the reset and terminal sessions.
    pub fn update(self: &Rc<Self>, w: &Value) {
        *self.state.borrow_mut() = w.clone();
        let a = Account::from_state(w);
        self.protected
            .set(!matches!(a.protection.as_deref(), Some("none")));
        *self.place.borrow_mut() = ArchiveDisk::from_state(w)
            .place
            .map(|p| format!(" ({p})"))
            .unwrap_or_default();
        self.secret_row
            .set_visible(secret_view(w).phase != Phase::None);
        self.destroy_row
            .set_visible(set::ResetArchive::from_state(w).asks());
        // The recycle bin: while the gallery is there (archive open).
        let gallery = alp_screen::model::setup::phones_can_connect(w);
        let was = self.trash_row.is_sensitive();
        self.trash_row.set_sensitive(gallery);
        if gallery && !was && self.gallery.is_mapped() {
            self.load_trash_count();
        }
        self.files_row.set_visible(set::has(w, "media_files"));
        self.fileman_row.set_visible(set::has(w, "file_manager"));
        self.people.row().set_visible(set::has(w, "faces"));
        self.search.update(w);
        self.term_row
            .set_visible(set::has(w, "user_shell") || set::has(w, "terminal"));
        if set::has(w, "user_shell") {
            let mut d = self.ctx.t("set.term.user.d");
            if let Some((used, limit)) = termwindow::user_space(w) {
                d.push('\n');
                d.push_str(
                    &self
                        .ctx
                        .fill("set.term.user.space", &[("used", &used), ("limit", &limit)]),
                );
            }
            self.term_row.set_subtitle(&esc(&d));
        }
        // alpd answers the mode only while the archive is open.
        let open = alp_screen::model::setup::phones_can_connect(w);
        let busy = self.immich_busy.get();
        self.immich_app.set_sensitive(open && !busy);
        if open && !busy {
            self.set_immich_app(!alp_screen::set::Phones::from_state(w).strict);
        }
        self.draw_drivers(w);
        self.card.update(&w["gpu"]);
        self.reboot.fill(w);
        self.disks.update(w);
        self.files.update(w);
        let run = self.reset.borrow().clone();
        if let Some(r) = run {
            self.follow_reset(&r, w);
        }
        self.follow_terminal(w);
        self.admin_win.follow(w);
        self.user_win.follow(w);
    }

    /// Puts the terminal windows over the screen (main.rs, once).
    pub fn attach_windows(&self, overlay: &gtk4::Overlay) {
        self.admin_win.attach(overlay);
        self.user_win.attach(overlay);
    }

    /// The screen locked: no terminal window stays over the lock screen
    /// (alpd ends the sessions too).
    pub fn close_windows(&self) {
        self.admin_win.close();
        self.user_win.close();
    }

    // -------------------------------------------------------- Secret folder

    // ---------------------------------------------------------- recycle bin

    /// "In the recycle bin now: 12 items." under the Recycle bin row.
    fn load_trash_count(self: &Rc<Self>) {
        let m = self.clone();
        self.ctx.run(trash_count, move |r| {
            let n = r.ok();
            let mut d = m.ctx.t("trash.d");
            if let Some(n) = n {
                d.push(' ');
                d.push_str(&m.ctx.fill("trash.now", &[("n", &n.to_string())]));
            }
            m.trash_row.set_subtitle(&esc(&d));
        });
    }

    /// Demo 0.31: popup, STOP!, LAST CHANCE!, then the ALP-OS Password;
    /// the trash is emptied for good.
    fn trash_wizard(self: &Rc<Self>) {
        let (me, back) = (self.clone(), self.ctx.clone());
        empty_bin(
            &self.ctx,
            self.gallery.clone().upcast(),
            move || back.back_to("gallery"),
            move |r| match r {
                Ok(()) => {
                    me.ctx.note.say("ok", &me.ctx.t("trash.emptied"));
                    me.load_trash_count();
                }
                Err(e) => me.ctx.fail(&e),
            },
        );
    }

    /// Deleting the Secret folder: the ALP-OS Password, not the folder's
    /// own (owner, 2026-12-22), then the last question with the slide.
    fn secret_delete_ask(self: &Rc<Self>) {
        let me = self.clone();
        let sure = move |pw: Zeroizing<String>| {
            let me = me.clone();
            me.ctx.clone().post_slow(
                "live/secret/delete/confirm",
                json!({"password": pw.as_str()}),
                move |r| match r {
                    Ok(v) => {
                        me.secret_delete(v["confirm"].as_str().unwrap_or_default().to_string());
                    }
                    Err(e) => me.ctx.fail(&e),
                },
            );
        };
        if self.protected.get() {
            dialogs::ask_password(&self.ctx, &self.page, "secret.delete.last", sure);
        } else {
            sure(Zeroizing::default());
        }
    }

    fn secret_delete(&self, confirm: String) {
        let ctx = &self.ctx;
        let (c1, c2) = (ctx.clone(), ctx.clone());
        dialogs::danger(
            ctx,
            Danger {
                step: None,
                title: ctx.t("secret.delete.last"),
                lead: ctx.t("secret.delete.last.sub"),
                lose: vec![ctx.t("secret.delete.lose")],
                keep: vec![ctx.t("secret.delete.keep")],
                warn: None,
                confirm: Confirm::Slide(ctx.t("secret.delete.slide")),
                working: None,
                on_cancel: Rc::new(move || c1.back_to("advanced")),
                on_confirm: Rc::new(move |h| {
                    let c = c2.clone();
                    c2.post_slow(
                        "live/secret/delete",
                        json!({"confirm": confirm}),
                        move |r| match r {
                            Ok(_) => {
                                c.refresh();
                                let c3 = c.clone();
                                dialogs::done_page(
                                    &c,
                                    &c.t("secret.deleted"),
                                    None,
                                    None,
                                    move || c3.back_to("advanced"),
                                );
                            }
                            Err(e) => h.fail(&e),
                        },
                    );
                }),
                extra: None,
            },
        );
    }

    // -------------------------------------------------------------- drivers

    /// The line of one driver: what the job says when it is this one's, else
    /// whether it is there.
    fn driver_words(&self, d: &Value, job: &Value) -> String {
        let t = &self.ctx.texts;
        let asked = self.driver_asked.borrow();
        let its = asked.as_deref().is_none_or(|a| d["pci_id"] == *a);
        let installed = d["installed"].as_bool().unwrap_or(false);
        let says = match job["state"].as_str() {
            Some("running") => true,
            // Nobody asked here: only one that is missing can have failed.
            Some("failed") => asked.is_some() || !installed,
            _ => false,
        };
        if says && its {
            job["message"].as_str().unwrap_or_default().to_string()
        } else if installed {
            text(t, "drivers.installed", "Installed")
        } else {
            format!(
                "{} · {}",
                text(t, "drivers.missing", "No driver yet"),
                d["limits"].as_str().unwrap_or_default()
            )
        }
    }

    fn draw_drivers(self: &Rc<Self>, w: &Value) {
        let list = w["network"]["drivers"].clone();
        let job = &w["network"]["drivers_job"];
        let items = list.as_array().cloned().unwrap_or_default();
        // Only the words changed: the rows and the keyboard stay.
        let key = format!("{list}{}", job["state"]);
        if *self.drivers_seen.borrow() == key {
            for (r, d) in self.driver_rows.borrow().iter().zip(&items) {
                r.set_subtitle(&esc(&self.driver_words(d, job)));
            }
            return;
        }
        *self.drivers_seen.borrow_mut() = key;
        for r in self.driver_rows.borrow_mut().drain(..) {
            self.drivers.remove(&r);
        }
        self.drivers.set_visible(!items.is_empty());
        let running = job["state"].as_str() == Some("running");
        for d in &items {
            let (Some(id), Some(name)) = (d["pci_id"].as_str(), d["name"].as_str()) else {
                continue;
            };
            let installed = d["installed"].as_bool().unwrap_or(false);
            let r = crate::icon_row(
                &format!("Wi-Fi · {name}"),
                "network-wireless-symbolic",
                Tone::Blue,
            );
            r.set_subtitle(&esc(&self.driver_words(d, job)));
            let b = if installed {
                style::button(
                    "edit-delete-symbolic",
                    &text(&self.ctx.texts, "drivers.remove", "Remove"),
                    &["flat"],
                )
            } else {
                style::button(
                    "folder-download-symbolic",
                    &text(&self.ctx.texts, "drivers.install", "Install"),
                    &["suggested-action"],
                )
            };
            b.set_valign(gtk4::Align::Center);
            b.set_sensitive(!running);
            let (m, id) = (self.clone(), id.to_string());
            b.connect_clicked(move |b| {
                let (m2, id2) = (m.clone(), id.clone());
                dialogs::ask_password(&m.ctx, b, "drivers.pw", move |pw| {
                    *m2.driver_asked.borrow_mut() = Some(id2.clone());
                    if installed {
                        let c = m2.ctx.clone();
                        m2.ctx.post(
                            "live/drivers/remove",
                            json!({"pci_id": id2, "password": pw.as_str()}),
                            move |r| match r {
                                Ok(_) => c.refresh(),
                                Err(e) => c.fail(&e),
                            },
                        );
                    } else {
                        m2.driver_danger(&id2, pw);
                    }
                });
            });
            r.add_suffix(&b);
            self.drivers.add(&r);
            self.driver_rows.borrow_mut().push(r);
        }
    }

    /// The warning before a driver goes in (diagram wifi-drivers, 3).
    fn driver_danger(&self, id: &str, pw: Zeroizing<String>) {
        let ctx = &self.ctx;
        let t = &ctx.texts;
        let (c1, c2, id) = (ctx.clone(), ctx.clone(), id.to_string());
        let pw = Rc::new(pw);
        dialogs::danger(
            ctx,
            Danger {
                step: None,
                title: text(t, "drivers.danger.title", "Install this driver?"),
                lead: text(
                    t,
                    "drivers.danger.lead",
                    "A driver runs with full access to this computer. ALP-OS downloads it from the maker's address and checks it before it goes in.",
                ),
                lose: vec![],
                keep: vec![text(
                    t,
                    "drivers.danger.keep",
                    "Your photos and settings. Remove brings the computer back to how it was.",
                )],
                warn: None,
                confirm: Confirm::Slide(text(t, "drivers.danger.slide", "Slide to install")),
                working: None,
                on_cancel: Rc::new(move || c1.back_to("advanced")),
                on_confirm: Rc::new(move |h| {
                    let c = c2.clone();
                    c2.post(
                        "live/drivers/install",
                        json!({"pci_id": id, "password": pw.as_str()}),
                        move |r| match r {
                            Ok(_) => {
                                c.refresh();
                                c.back_to("advanced");
                            }
                            Err(e) => h.fail(&e),
                        },
                    );
                }),
                extra: None,
            },
        );
    }

    // ----------------------------------------------------- Immich app switch

    fn set_immich_app(&self, on: bool) {
        self.quiet.set(true);
        self.immich_app.set_active(on);
        self.quiet.set(false);
    }

    fn immich_app_changed(self: &Rc<Self>, on: bool) {
        let ctx = self.ctx.clone();
        if !on {
            let me = self.clone();
            self.immich_busy.set(true);
            self.immich_app.set_sensitive(false);
            ctx.post("live/pair/strict", json!({"on": true}), move |r| {
                me.immich_busy.set(false);
                me.immich_app.set_sensitive(true);
                if let Err(e) = r {
                    me.set_immich_app(true);
                    me.ctx.fail(&e);
                } else {
                    me.ctx.note.set("");
                    me.ctx.refresh();
                }
            });
            return;
        }
        self.set_immich_app(false);
        let me = self.clone();
        dialogs::ask_password(&ctx, &self.immich_app, "confirm.strictoff", move |_pw| {
            me.immich_app_danger();
        });
    }

    fn immich_app_danger(&self) {
        let ctx = &self.ctx;
        let (c1, c2) = (ctx.clone(), ctx.clone());
        dialogs::danger(
            ctx,
            Danger {
                step: None,
                title: ctx.t("danger.strict.title"),
                lead: ctx.t("danger.strict.lead"),
                lose: vec![ctx.t("danger.strict.lose")],
                keep: vec![ctx.t("danger.strict.keep")],
                warn: None,
                confirm: Confirm::Slide(ctx.t("danger.strict.slide")),
                working: None,
                on_cancel: Rc::new(move || c1.back_to("advanced")),
                on_confirm: Rc::new(move |h| {
                    let c = c2.clone();
                    c2.post("live/pair/strict", json!({"on": false}), move |r| match r {
                        Ok(_) => {
                            c.refresh();
                            let c3 = c.clone();
                            dialogs::done_page(
                                &c,
                                &c.t("danger.strict.ok"),
                                None,
                                None,
                                move || c3.back_to("advanced"),
                            );
                        }
                        Err(e) => h.fail(&e),
                    });
                }),
                extra: None,
            },
        );
    }

    // ------------------------------------------------ maintenance terminal

    /// Ctrl+Alt+Shift+T (ADR 0043, ADR 0047): the maintenance terminal, an
    /// `admin` shell with sudo in a window over the screen, after the
    /// ALP-OS Password. Pressed again while it is open (or hidden), it
    /// brings that window to the front. Off (with a word why) when this
    /// computer has no ALP-OS Password.
    pub fn admin_shell(self: &Rc<Self>) {
        if self.admin_win.is_open() {
            self.admin_win.show_front();
            return;
        }
        let w = self.state.borrow().clone();
        if !set::has(&w, "admin_shell") {
            return;
        }
        let ctx = &self.ctx;
        if matches!(w["lock"]["protection"].as_str(), None | Some("none")) {
            let c = ctx.clone();
            dialogs::done_page(
                ctx,
                &ctx.t("err.admin_shell.no_password"),
                None,
                Some(&ctx.t("term.set_password")),
                move || c.back_to("password"),
            );
            return;
        }
        let m = self.clone();
        dialogs::ask_password(ctx, &ctx.stack, "adminsh.pw", move |pw| {
            m.admin_win.open(pw);
        });
    }

    /// The session runs (from the state): the photo frame waits, alpd
    /// decides when the console locks.
    pub fn admin_shell_running(&self) -> bool {
        self.state.borrow()["admin_shell"]["state"].as_str() == Some("running")
    }

    // ------------------------------------------------------------ terminal

    fn start_terminal(self: &Rc<Self>) {
        let w = self.state.borrow().clone();
        if set::has(&w, "user_shell") {
            if self.user_win.is_open() {
                self.user_win.show_front();
                return;
            }
            // Its home is on the archive: say why before asking anything.
            if !termwindow::user_archive_open(&w) {
                self.user_shell_refused(&alp_screen::api::ApiError {
                    key: "user_shell.no_archive".into(),
                    message: String::new(),
                    status: 409,
                    retry_after: 0,
                    index: None,
                });
                return;
            }
        }
        let me = self.clone();
        dialogs::ask_password(&self.ctx, &self.page, "term.pw", move |pw| {
            me.open_terminal_with(pw.as_str().to_string());
        });
    }

    /// The Settings terminal did not open: say why, with a way on.
    fn user_shell_refused(&self, e: &alp_screen::api::ApiError) {
        let ctx = &self.ctx;
        ctx.fail(e);
        let c = ctx.clone();
        if e.key == "user_shell.no_password" {
            dialogs::done_page(
                ctx,
                &ctx.err_text(e),
                None,
                Some(&ctx.t("term.set_password")),
                move || c.back_to("password"),
            );
        } else {
            dialogs::done_page(
                ctx,
                &ctx.err_text(e),
                None,
                Some(&ctx.t("common.back")),
                move || c.back_to("advanced"),
            );
        }
    }

    /// Asks alpd for a terminal with this password (after the password
    /// question; VM tests call it directly, main.rs `test_press`): the
    /// window over the screen when alpd has the limited user, else the
    /// older web Terminal.
    pub fn open_terminal_with(self: &Rc<Self>, pw: String) {
        if set::has(&self.state.borrow(), "user_shell") {
            *self.term_answer.borrow_mut() = "waiting".into();
            self.user_win.open(Zeroizing::new(pw));
            return;
        }
        let secret = Zeroizing::new(pw);
        let m = self.clone();
        let here = |c: &Ctx| c.stack.visible_child_name();
        let from = here(&self.ctx);
        self.ctx.run(
            move |c| c.post("live/terminal/start", &json!({"password": secret.as_str()})),
            move |r| {
                // The person went on to another page: not pulled back.
                if here(&m.ctx) != from {
                    if r.is_ok() {
                        m.stop_session();
                    }
                    return;
                }
                m.terminal_answer(r);
            },
        );
    }

    /// A Terminal window is running (VM test diagnostics).
    pub fn terminal_running(&self) -> bool {
        self.term.borrow().is_some() || self.user_win.is_open()
    }

    /// alpd's last answer to a Terminal start, in a word or an error key
    /// (VM test diagnostics; never the address, which is the secret).
    pub fn last_terminal_answer(&self) -> String {
        self.term_answer.borrow().clone()
    }

    /// The person used a Terminal window since the last look.
    pub fn take_touched(&self) -> bool {
        let web = self
            .term
            .borrow()
            .as_ref()
            .is_some_and(|t| t.child.take_touched());
        web | self.admin_win.take_touched() | self.user_win.take_touched()
    }

    fn terminal_answer(self: &Rc<Self>, r: Result<Value, alp_screen::api::ApiError>) {
        *self.term_answer.borrow_mut() = match &r {
            Ok(v) if v["url"].as_str().is_some_and(set::terminal_url_ok) => "ok".into(),
            Ok(_) => "url-bad".into(),
            Err(e) => format!("error:{}", e.key),
        };
        let ctx = &self.ctx;
        let back = {
            let c = ctx.clone();
            move || c.back_to("advanced")
        };
        match r {
            Err(e) => {
                ctx.fail(&e);
                if e.key == "terminal.no_password" {
                    let c = ctx.clone();
                    dialogs::done_page(
                        ctx,
                        &ctx.err_text(&e),
                        None,
                        Some(&ctx.t("term.set_password")),
                        move || c.back_to("password"),
                    );
                } else {
                    dialogs::done_page(
                        ctx,
                        &ctx.err_text(&e),
                        None,
                        Some(&ctx.t("common.back")),
                        back,
                    );
                }
            }
            Ok(v) => {
                let url = v["url"].as_str().filter(|u| set::terminal_url_ok(u));
                match url {
                    None => {
                        ctx.post("live/terminal/stop", json!({}), |_| {});
                        let t = ctx.t("term.url.bad");
                        let mut m = set::Msg::new("term.url", set::Lv::Warn, &t);
                        m.key = Some("term.url".into());
                        ctx.errs.borrow_mut().add(m, dialogs::now());
                        let _ = ctx.tx.send(crate::Msg::ErrorsChanged);
                        dialogs::done_page(ctx, &t, None, Some(&ctx.t("common.back")), back);
                    }
                    Some(u) => self.show_terminal(u),
                }
            }
        }
    }

    /// The terminal in its own window (a locked viewer: only its own local
    /// address, no new windows, no downloads, no developer tools). This
    /// screen shows "Opening the Terminal…" underneath.
    fn show_terminal(self: &Rc<Self>, url: &str) {
        let ctx = &self.ctx;
        self.end_terminal();
        let m = self.clone();
        let child = crate::webproc::start(Kind::Terminal, url, None, move |how| {
            m.end_terminal();
            match how {
                Ended::Home | Ended::Secret | Ended::Upload | Ended::Search | Ended::Bar(_) => {
                    m.ctx.back_to("advanced")
                }
                Ended::Stopped => {
                    let c = m.ctx.clone();
                    dialogs::done_page(
                        &m.ctx,
                        &m.ctx.t("term.stopped"),
                        None,
                        Some(&m.ctx.t("common.back")),
                        move || c.back_to("advanced"),
                    );
                }
            }
        });
        let Some(child) = child else {
            ctx.post("live/terminal/stop", json!({}), |_| {});
            let c = ctx.clone();
            dialogs::done_page(
                ctx,
                &ctx.t("term.fail"),
                None,
                Some(&ctx.t("common.back")),
                move || c.back_to("advanced"),
            );
            return;
        };
        let wait = style::text(&ctx.t("term.opening"), &["lead"], true);
        wait.set_margin_top(style::px(40));
        let m = self.clone();
        let page = dialogs::sub_window(
            ctx,
            &ctx.t("set.term"),
            None,
            None,
            move || {
                m.end_terminal();
                m.ctx.back_to("advanced");
            },
            &wait,
        );
        *self.term.borrow_mut() = Some(Rc::new(Term {
            child,
            started: Instant::now(),
            seen_on: Cell::new(false),
        }));
        ctx.show_page("terminal", &page);
    }

    /// Closes the window and ends the session on alpd.
    fn end_terminal(&self) {
        // Taken out first: dropping the window's handle stops it.
        let old = self.term.borrow_mut().take();
        if old.is_some() {
            drop(old);
            self.stop_session();
        }
    }

    /// Ends the session on alpd; one that goes on is told.
    fn stop_session(&self) {
        let c = self.ctx.clone();
        self.ctx.post("live/terminal/stop", json!({}), move |r| {
            if let Err(e) = r
                && c.open.get()
            {
                c.fail(&e);
            }
        });
    }

    fn follow_terminal(self: &Rc<Self>, w: &Value) {
        let Some(t) = self.term.borrow().clone() else {
            return;
        };
        match w["terminal"]["state"].as_str() {
            Some("off") => {}
            // Not told: nothing is known about it.
            None => return,
            Some(_) => {
                t.seen_on.set(true);
                return;
            }
        }
        if t.seen_on.get() || t.started.elapsed() > Duration::from_secs(8) {
            self.end_terminal();
            let c = self.ctx.clone();
            dialogs::done_page(
                &self.ctx,
                &self.ctx.t("term.ended"),
                Some(&self.ctx.t("term.ended.d")),
                Some(&self.ctx.t("common.back")),
                move || c.back_to("advanced"),
            );
        }
    }

    // --------------------------------------------------------------- reset

    /// Destroy archive: STOP!, then LAST CHANCE! with the two ways (demo
    /// 0.48, ADR 0097). An archive in a folder has no disk of its own to
    /// write over: it keeps the older pages.
    fn destroy(self: &Rc<Self>, pw: Rc<Zeroizing<String>>) {
        if set::ResetArchive::from_state(&self.state.borrow()) != set::ResetArchive::Pool {
            return self.reset_danger(pw, true, 1, None);
        }
        let names = set::reset_erases(&self.state.borrow());
        let names = if names.is_empty() {
            self.ctx.t("reset.ask.where.pool")
        } else {
            set::list_names(&names)
        };
        let me = self.clone();
        self.show_wizard(Wizard::archive_stop(&names), move |w| {
            if *w.state() != State::Confirmed {
                return me.ctx.back_to("advanced");
            }
            // alpd checks the password again and says which disks it would
            // erase now, and how long writing over them takes.
            let (m, pw2) = (me.clone(), pw.clone());
            let body = json!({"password": pw.as_str(), "erase_archive": true});
            let left = me.show_looking();
            me.ctx.post_slow("live/reset/confirm", body, move |r| {
                if left.get() {
                    return;
                }
                match r {
                    Err(e) => m.destroy_failed(&e),
                    Ok(v) => m.destroy_last(pw2.clone(), set::reset_last(&v)),
                }
            });
        });
    }

    /// A slow disk needs seconds to answer: say so, with a way back. The
    /// cell tells whether it was taken.
    fn show_looking(&self) -> Rc<Cell<bool>> {
        let left = Rc::new(Cell::new(false));
        let spin = gtk4::Spinner::builder()
            .spinning(true)
            .width_request(style::px(48))
            .height_request(style::px(48))
            .halign(gtk4::Align::Center)
            .build();
        let line = style::text(&self.ctx.t("disks.checking"), &["lead"], true);
        let back = style::button(
            "go-previous-symbolic",
            &self.ctx.t("common.back"),
            &["pill"],
        );
        back.set_halign(gtk4::Align::Center);
        let (c, l) = (self.ctx.clone(), left.clone());
        back.connect_clicked(move |_| {
            l.set(true);
            c.back_to("advanced");
        });
        let page = style::scroll(&style::panel(
            &[spin.upcast_ref(), line.upcast_ref(), back.upcast_ref()],
            620,
        ));
        self.ctx.show_page("danger", &page);
        left
    }

    fn destroy_last(self: &Rc<Self>, pw: Rc<Zeroizing<String>>, last: set::ResetLast) {
        let Some(safe_secs) = last.safe_seconds else {
            // No disk of the archive is connected: nothing to choose.
            return self.reset_danger(pw, true, 3, Some(Rc::new(last)));
        };
        let choice = Choice {
            safe_secs,
            encrypted: last.encrypted,
            many: last.erases.len() > 1,
            missing: set::list_names(&last.missing),
        };
        let w = Wizard::archive_last(&set::list_names(&last.erases), choice);
        let me = self.clone();
        self.show_wizard(w, move |w| {
            let (State::Confirmed, Some(way)) = (w.state(), w.way) else {
                return me.ctx.back_to("advanced");
            };
            let m = me.clone();
            me.ask_reset(true, way == Way::Safe);
            let body = json!({"password": pw.as_str(), "confirm": last.token,
                              "erase_archive": true, "way": way.word()});
            me.ctx.post("live/reset", body, move |r| match r {
                Err(e) => m.destroy_failed(&e),
                Ok(v) => {
                    m.close_gate();
                    m.reset_progress(v["job"]["message"].as_str());
                }
            });
        });
    }

    /// Nothing was deleted: back to Advanced, with why.
    fn destroy_failed(&self, e: &ApiError) {
        self.ctx.note.say("bad", &self.ctx.err_text(e));
        self.ctx.back_to("advanced");
    }

    /// A delete wizard over the whole screen. "danger": its action holds
    /// the password, so the screen lock removes it.
    fn show_wizard(&self, w: Wizard, on_end: impl Fn(&Wizard) + 'static) {
        let shade = gtk4::Box::builder().hexpand(true).vexpand(true).build();
        let gone = shade.downgrade();
        let page = crate::delete_page::DeletePage::with_end(w, self.ctx.texts.clone(), move |w| {
            // Nothing on the page works while alpd answers.
            if let Some(s) = gone.upgrade() {
                s.set_sensitive(false);
            }
            on_end(w);
        });
        page.root.set_hexpand(true);
        shade.append(&page.root);
        self.ctx.show_page("danger", &shade);
    }

    /// The three screens: button, button, slide (0.2.7 `resetDanger`).
    /// `erase`: the person chose to erase the archive too ([`Self::reset_ask`]);
    /// otherwise it is kept and the pages say what opens it again.
    /// `last`: what `reset/confirm` answered when the second screen was
    /// confirmed (review S4): the third screen names the photo disks
    /// erased as connected then, and the slide sends that token, which
    /// alpd bound to those disks (or to keeping them).
    fn reset_danger(
        self: &Rc<Self>,
        pw: Rc<Zeroizing<String>>,
        erase: bool,
        step: usize,
        last: Option<Rc<set::ResetLast>>,
    ) {
        let ctx = &self.ctx;
        let place = self.place.borrow().clone();
        // Never say "encrypted" or "recovery key" for open files (owner
        // 2026-11-29, ADR 0029).
        let locked = alp_screen::model::setup::locked_files(&self.state.borrow());
        let kind = set::ResetArchive::from_state(&self.state.borrow());
        let erase = erase && kind.asks();
        let texts = set::reset_texts(kind, locked, erase);
        // Disks ALP-OS prepared (a pool, one or a two-disk copy): erased back
        // to plain exFAT disks only when the person chose that (owner
        // report 0.2.93, decision 2026-12-21). On the last screen, the disks
        // alpd found connected (review S4).
        let state_disks = set::reset_erases(&self.state.borrow());
        let (erases, missing) = match &last {
            // What alpd says now, also when that is no disk at all.
            Some(l) if erase => (l.erases.clone(), l.missing.clone()),
            _ => (state_disks.clone(), vec![]),
        };
        let names = if erases.is_empty() {
            ctx.t("reset.ask.where.pool")
        } else {
            set::list_names(&erases)
        };
        let fill = |k: &str| ctx.fill(k, &[("names", &names), ("name", &place)]);
        let mut lose: Vec<String> = texts
            .lose
            .iter()
            // Every disk of the pool unplugged: only the "not connected" line.
            .filter(|k| {
                !(k.starts_with("reset.lose.pool") && erases.is_empty() && !missing.is_empty())
            })
            .map(|k| fill(k))
            .collect();
        if erase && !missing.is_empty() {
            lose.insert(
                lose.len() - 1,
                ctx.fill(
                    "reset.lose.pool.missing",
                    &[("names", &set::list_names(&missing))],
                ),
            );
        }
        let keep: Vec<String> = texts.keep.iter().map(|k| fill(k)).collect();
        let cancel: Rc<dyn Fn()> = {
            let c = ctx.clone();
            Rc::new(move || c.back_to("advanced"))
        };
        let d = match step {
            1 => Danger {
                step: Some((1, 3)),
                title: ctx.t(texts.title),
                lead: ctx.t(texts.lead),
                lose,
                keep: vec![],
                warn: None,
                confirm: Confirm::Button(ctx.t("danger.continue")),
                working: None,
                on_cancel: cancel,
                on_confirm: {
                    let (m, pw) = (self.clone(), pw.clone());
                    Rc::new(move |_| m.reset_danger(pw.clone(), erase, 2, None))
                },
                extra: None,
            },
            2 => Danger {
                step: Some((2, 3)),
                title: ctx.t("reset.2.title"),
                lead: ctx.t(texts.lead2),
                lose: vec![],
                keep,
                warn: Some(ctx.t(texts.warn2)),
                confirm: Confirm::Button(ctx.t("danger.continue")),
                working: None,
                on_cancel: cancel,
                on_confirm: {
                    // The last-chance token now (the daemon checks the
                    // password again and answers the disks it would erase,
                    // or refuses to keep an archive nobody could open).
                    let (m, pw) = (self.clone(), pw.clone());
                    Rc::new(move |h| {
                        h.working();
                        let secret = Zeroizing::new(pw.as_str().to_string());
                        let (m2, pw2) = (m.clone(), pw.clone());
                        m.ctx.clone().run(
                            move |c| {
                                c.post(
                                    "live/reset/confirm",
                                    &json!({"password": secret.as_str(), "erase_archive": erase}),
                                )
                            },
                            move |r| match r {
                                Err(e) => h.fail(&e),
                                Ok(v) => m2.reset_danger(
                                    pw2.clone(),
                                    erase,
                                    3,
                                    Some(Rc::new(set::reset_last(&v))),
                                ),
                            },
                        );
                    })
                },
                extra: None,
            },
            _ => {
                let (m, pw) = (self.clone(), pw.clone());
                let token = last.as_ref().map(|l| l.token.clone()).unwrap_or_default();
                Danger {
                    step: Some((3, 3)),
                    title: ctx.t("reset.3.title"),
                    lead: ctx.t(texts.lead3),
                    lose,
                    keep: vec![],
                    warn: Some(ctx.t("danger.cannot")),
                    confirm: Confirm::Slide(ctx.t(texts.slide)),
                    working: Some(ctx.t(texts.working)),
                    on_cancel: cancel,
                    on_confirm: Rc::new(move |h| {
                        let secret = Zeroizing::new(pw.as_str().to_string());
                        let token = token.clone();
                        let m = m.clone();
                        m.ask_reset(erase, false);
                        m.ctx.clone().run(
                            move |c| {
                                c.post(
                                    "live/reset",
                                    &json!({"password": secret.as_str(), "confirm": token,
                                            "erase_archive": erase}),
                                )
                            },
                            move |r| match r {
                                Err(e) => h.fail(&e),
                                Ok(v) => {
                                    m.close_gate();
                                    m.reset_progress(v["job"]["message"].as_str());
                                }
                            },
                        );
                    }),
                    extra: None,
                }
            }
        };
        dialogs::danger(ctx, d);
    }

    /// Just before the request: its page may be made before the answer.
    fn ask_reset(&self, erase: bool, safe: bool) {
        self.asked.set((Some(erase), safe));
        *self.reset.borrow_mut() = None;
    }

    pub fn has_reset_page(&self) -> bool {
        self.reset.borrow().is_some()
    }

    /// The reset job: erasing can take many minutes on a big stick. It is
    /// done when the lock state is `setup` again; alpd then restarts.
    pub fn reset_progress(self: &Rc<Self>, first: Option<&str>) {
        if self.has_reset_page() {
            return;
        }
        let (erase, safe) = self.asked.get();
        let ctx = &self.ctx;
        let hero = style::hero("view-refresh-symbolic", Tone::Warn);
        let run_title = if erase == Some(true) {
            "reset.run.title"
        } else {
            "reset.run.title.keep"
        };
        let title = style::text(&ctx.t(run_title), &["title-1"], true);
        let sub = style::text(
            &ctx.t(if safe {
                "reset.run.safe"
            } else {
                "reset.run.sub"
            }),
            &["lead"],
            true,
        );
        let bar = gtk4::ProgressBar::builder().fraction(0.05).build();
        bar.set_accessible_role(gtk4::AccessibleRole::Img);
        let line = style::text(
            first.unwrap_or(&ctx.t("reset.working")),
            &["dim-label"],
            true,
        );
        let end = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .build();
        let page = style::scroll(&style::panel(
            &[
                hero.upcast_ref(),
                title.upcast_ref(),
                sub.upcast_ref(),
                bar.upcast_ref(),
                line.upcast_ref(),
                end.upcast_ref(),
            ],
            620,
        ));
        ctx.show_page("reset", &page);
        *self.reset.borrow_mut() = Some(Rc::new(ResetRun {
            erase,
            safe,
            sub,
            bar,
            line,
            end,
            fin: Cell::new(false),
            last: RefCell::new(String::new()),
        }));
        ctx.refresh();
    }

    /// A format to go back to after sign-in.
    pub fn formatting(&self) -> bool {
        self.disks.formatting()
    }

    fn follow_reset(self: &Rc<Self>, r: &Rc<ResetRun>, w: &Value) {
        if r.fin.get() {
            return;
        }
        let ctx = &self.ctx;
        let job = set::job(w, "reset");
        if let Some(j) = &job {
            let p = j.percent.max(2);
            r.bar.set_fraction(p as f64 / 100.0);
            r.bar
                .update_property(&[gtk4::accessible::Property::Label(&format!("{p} %"))]);
            let over = r.safe || w["archive"]["job"]["step"].as_str() == Some("overwriting");
            r.sub.set_label(&match (over, j.seconds_left) {
                (false, _) => ctx.t("reset.run.sub"),
                (true, None) => ctx.t("reset.run.safe"),
                (true, Some(s)) => ctx.fill("reset.run.safe.left", &[("time", &about_time(s))]),
            });
            if !j.message.is_empty() {
                r.line.set_label(&j.message);
                *r.last.borrow_mut() = j.message.clone();
            }
            if j.state == "failed" {
                r.fin.set(true);
                *self.reset.borrow_mut() = None;
                r.line.set_visible(false);
                let msg = j
                    .error
                    .clone()
                    .filter(|e| !e.is_empty())
                    .unwrap_or_else(|| text(&ctx.texts, "reset.failed", &j.message));
                r.end.append(&style::Note::new("bad", &msg).root);
                let b = style::button("go-previous-symbolic", &ctx.t("common.back"), &["pill"]);
                b.set_halign(gtk4::Align::Center);
                let c = ctx.clone();
                b.connect_clicked(move |_| c.back_to("advanced"));
                r.end.append(&b);
                // It may have failed behind the lock page.
                ctx.go("reset");
                return;
            }
        }
        let setup_again = w["lock"]["state"].as_str() == Some("setup");
        if setup_again && job.as_ref().is_none_or(|j| j.state == "done") {
            r.fin.set(true);
            *self.reset.borrow_mut() = None;
            let last = r.last.borrow().clone();
            let c = ctx.clone();
            // alpd restarts the computer by itself a few seconds later (its
            // power job then takes the whole screen); the button only asks
            // for it sooner. Setup starts after the restart, never on this
            // screen's old state (owner's 0.2.89 report).
            dialogs::done_page(
                ctx,
                &ctx.t(match r.erase {
                    Some(true) => "reset.ok",
                    Some(false) => "reset.ok.keep",
                    None => "reset.run.title.keep",
                }),
                (!last.is_empty()).then_some(last.as_str()),
                Some(&ctx.t("reset.go")),
                move || crate::pages::power_off(&c, true),
            );
        }
    }
}

/// Demo 0.29 (Settings > Advanced): the group as a card with its heading
/// and a coloured sign inside, and every button at the end of a row the
/// same width, its words wrapped instead of cut off.
fn as_card(g: &adw::PreferencesGroup, icon: &str, tone: Tone, danger: bool) {
    g.add_css_class("advg");
    if danger {
        g.add_css_class("danger");
    }
    // libadwaita: group > box > [header box, list box]. The sign goes at
    // the start of the header; without that shape the card has none.
    if let Some(header) = g
        .first_child()
        .and_then(|b| b.first_child())
        .and_downcast::<gtk4::Box>()
    {
        let sign = style::chip(icon, tone, 16);
        sign.add_css_class("advh-sign");
        sign.set_valign(gtk4::Align::Center);
        header.prepend(&sign);
    }
    widen_buttons(g.upcast_ref());
}

fn widen_buttons(w: &gtk4::Widget) {
    let mut c = w.first_child();
    while let Some(x) = c {
        if let Some(b) = x.downcast_ref::<gtk4::Button>()
            && b.css_classes()
                .iter()
                .all(|k| k != "circular" && k != "help")
            && (b.label().is_some()
                || b.child()
                    .is_some_and(|c| c.is::<gtk4::Box>() || c.is::<adw::ButtonContent>()))
        {
            b.add_css_class("adv-act");
            if let Some(l) = b.child().and_downcast::<gtk4::Label>() {
                l.set_wrap(true);
                l.set_justify(gtk4::Justification::Center);
            }
        }
        widen_buttons(&x);
        c = x.next_sibling();
    }
}

/// Emptying the recycle bin for good (demo 0.31; from Files too, demo
/// 0.38): popup, STOP!, LAST CHANCE!, then the ALP-OS Password over
/// `parent`. `back` shows the page it was asked from again; `done` gets
/// alpd's answer.
pub(crate) fn empty_bin(
    ctx: &Ctx,
    parent: gtk4::Widget,
    back: impl Fn() + 'static,
    done: impl Fn(Result<(), alp_screen::api::ApiError>) + 'static,
) {
    let (c, done) = (ctx.clone(), Rc::new(done));
    // The count of this moment: the warning names how many are erased, and
    // without it nothing is offered.
    ctx.run(trash_count, move |n| {
        let n = match n {
            Ok(n) => n,
            Err(e) => return done(Err(e)),
        };
        let w = alp_screen::delete_wizard::Wizard::photo_trash(Some(n));
        let shade = gtk4::Box::builder().hexpand(true).vexpand(true).build();
        let c2 = c.clone();
        let page = crate::delete_page::DeletePage::new(w, c.texts.clone(), move |ok| {
            back();
            if !ok {
                return;
            }
            let (c3, done) = (c2.clone(), done.clone());
            dialogs::ask_password(&c2, &parent, "trash.pw.title", move |pw| {
                let done = done.clone();
                let body = json!({"password": pw.as_str()});
                c3.run(
                    // alpd notes every file in the bin first.
                    move |c| c.post_slow("live/gallery/trash/empty", &body),
                    move |r| done(r.map(|_| ())),
                );
            });
        });
        page.root.set_hexpand(true);
        shade.append(&page.root);
        c.show_page("trash", &shade);
    });
}

/// How many files are in the recycle bin.
pub(crate) fn trash_count(c: &Client) -> Result<u64, ApiError> {
    c.get("live/gallery/trash/count")?["count"]
        .as_u64()
        .ok_or_else(ApiError::unreachable)
}
