// SPDX-License-Identifier: AGPL-3.0-or-later
//! `alp-screen`: the native local screen (ADR 0028 #5). First screens: sign
//! in and home. Every action is a call to alpd; nothing here decides.
//!
//! Threads: alpd calls run on worker threads and hand results back to the
//! GTK main loop through a channel polled with a timeout, so the screen never
//! waits on alpd.

mod account;
mod activity;
mod advanced;
mod chain;
mod copy_page;
mod delete_page;
mod dialogs;
mod disk;
mod disk_page;
mod disks;
mod display;
mod export_page;
mod fileman;
mod files;
mod files3;
mod finder;
mod gallery;
mod home3;
mod import_page;
mod install;
mod keynav;
#[cfg(test)]
mod keytests;
#[cfg(test)]
mod keywalk;
mod lockalert;
mod lockdown;
mod messages;
mod msglog;
mod network;
mod notes_page;
mod pages;
mod pairing;
mod people_page;
mod phones;
mod photo_chooser;
mod photos;
mod power;
mod quicklook;
mod refresh;
mod restore_page;
mod saver;
mod search_page;
mod secret_page;
mod setup;
mod status_window;
mod style;
mod syslog;
mod termwin;
mod topbar;
mod webproc;
mod welcome;
mod where_page;
mod work_panel;

use alp_screen::api::{ApiError, Client};
use alp_screen::i18n::{self, Texts};
use alp_screen::model::{self, Screen};
use gtk4::prelude::*;
use gtk4::{gio, glib};
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use style::Tone;

const APP_ID: &str = "org.alparchive.Screen";
/// How often the state is read (the web console uses the same pace).
const POLL: Duration = Duration::from_secs(2);

enum Msg {
    /// The state as it was read; shown as `State` unless it is out of date.
    Read(alp_screen::api::StateRead),
    State(Result<Value, ApiError>),
    SignedIn(Result<Value, ApiError>),
    Install(install::InstallMsg),
    Pair(pairing::PairMsg),
    Setup(setup::SetupMsg),
    Start(welcome::StartMsg),
    Where(where_page::WhereMsg),
    /// Read the state now (a setup step was left).
    Refresh,
    /// Restart (`true`) or switch off, with the progress page.
    PowerStart(bool),
    /// alpd's answer to `power/off`.
    Power(Result<Value, ApiError>),
    /// The list of messages behind the (i) changed.
    ErrorsChanged,
    /// Open the activity log (from the messages window or Settings > Advanced).
    OpenLog,
    /// The system log (Settings > Advanced).
    OpenSysLog,
    OpenFileManager,
}

struct Ui {
    texts: Rc<Texts>,
    client: Arc<Client>,
    tx: mpsc::Sender<Msg>,
    stack: gtk4::Stack,
    bar: topbar::TopBar,
    /// The last state for the top bar, and whether the console is open and
    /// on a first-start page (the bar is drawn again on every page change).
    last_bar: RefCell<Option<model::bar::Bar>>,
    open: Rc<Cell<bool>>,
    in_setup: Cell<bool>,
    /// The line on the neutral page, shown while alpd does not answer.
    wait_label: gtk4::Label,
    /// alpd has answered at least once.
    seen_state: Cell<bool>,
    lock: LockUi,
    home: HomeUi,
    gallery_url: RefCell<Option<String>>,
    /// alpd says the gallery is not starting (Restart gallery shows).
    gallery_stuck: Cell<bool>,
    /// Why there is no gallery yet (alpd's words), for the Photos page.
    gallery_why: RefCell<String>,
    /// There was no gallery to open at the last look.
    gallery_awaited: Cell<bool>,
    gallery: Rc<photos::PhotosUi>,
    /// The 0.3 Home tiles (`home_view`).
    tiles: Rc<home3::Home3>,
    /// The status window on the left of Home (demo 0.36).
    status: Rc<status_window::StatusWin>,
    /// The Files page, with Import.
    files3: Rc<files3::FilesUi>,
    /// The Health page behind the Health tile.
    inst: Rc<install::InstallUi>,
    power: Rc<power::PowerUi>,
    where_: Rc<where_page::WhereUi>,
    pair: Rc<pairing::PairUi>,
    setup: Rc<setup::SetupUi>,
    start: Rc<welcome::StartUi>,
    set: SettingsUi,
    saver: Rc<saver::SaverUi>,
    msgs: Rc<messages::MessagesUi>,
    log: Rc<msglog::MsgLogUi>,
    syslog: Rc<syslog::SysLogUi>,
    fileman: Rc<fileman::FileManUi>,
    /// Home's "too hot" in the bottom bar.
    home_heat: gtk4::Box,
    home_stick: BarNote,
    /// Over every page.
    away: BarNote,
    lock_alert: Rc<lockalert::LockAlert>,
    home_alert: Rc<lockalert::LockAlert>,
    reminders: Rc<messages::Reminders>,
    /// Smart search in Home's status window.
    search: Rc<search_page::SearchNote>,
    errs: Rc<RefCell<alp_screen::set::ErrLog>>,
    local: Rc<Cell<alp_screen::set::LocalPrefs>>,
    /// When the screen was last touched, and when alpd was last told.
    last_touch: Cell<std::time::Instant>,
    last_ping: Cell<std::time::Instant>,
    /// Seconds without use until the screen locks (from the state).
    idle_secs: Cell<u64>,
    zone: RefCell<Option<String>>,
}

/// The sign-in page's changing parts.
struct LockUi {
    clock: gtk4::Label,
    date: gtk4::Label,
    status: gtk4::Label,
    badge: gtk4::Image,
    password: gtk4::PasswordEntry,
    sign_in: gtk4::Button,
    error: style::Note,
    heat: gtk4::Box,
    stick: BarNote,
    tiles: LockTiles,
    /// The live activity graphs (shown when chosen in Settings > Display).
    activity: gtk4::Widget,
}

/// The lock screen's two tiles (demo 0.28, S14: Disks and Phones, from
/// `lock_view`). An item the owner hid in Settings is left out, and a line
/// under the tiles says something is hidden.
struct LockTiles {
    disks: Tile,
    phones: Tile,
    hidden: gtk4::Label,
}

impl LockTiles {
    fn show(&self, texts: &Texts, v: &alp_screen::lock_view::LockView, archive_locked: bool) {
        let fill = |tile: &Tile, t: Option<&alp_screen::lock_view::LockTile>| {
            tile.frame.set_visible(t.is_some());
            if let Some(t) = t {
                let line = |i: usize| t.lines.get(i).map(|l| l.text(texts)).unwrap_or_default();
                tile.set(&line(0), &line(1), t.tone == "warn");
            }
        };
        fill(&self.disks, v.disks.as_ref());
        if archive_locked && v.disks.is_some() {
            // Owner report 0.2.89: not a vague "locked" or a red health
            // word, but what opens it (the password field below).
            self.disks.set(
                &texts.t("lock.archive.locked"),
                &texts.t("lock.archive.locked.d"),
                true,
            );
        }
        fill(&self.phones, v.phones.as_ref());
        self.hidden.set_visible(v.hidden_note);
    }
}

/// The home page's changing parts.
struct HomeUi {
    photos_btn: gtk4::Button,
}

/// The settings page's changing parts.
struct SettingsUi {
    about: Rc<pages::AboutUi>,
    time: Rc<pages::TimeUi>,
    power: Rc<pages::PowerUi>,
    phones: Rc<phones::PhonesUi>,
    account: Rc<account::AccountUi>,
    disk: Rc<disk::DiskUi>,
    display: Rc<display::DisplayUi>,
    /// Settings > Mouse and touchpad (demo 0.36).
    mouse: Rc<display::mouse::MouseUi>,
    chain: Rc<chain::ChainUi>,
    adv: Rc<advanced::AdvancedUi>,
    /// Settings > Notifications and logs (0.3 S17).
    notes: Rc<notes_page::NotesPage>,
    /// This screen runs from the install stick (the install pages work).
    can_install: Cell<bool>,
    note: Rc<style::Note>,
    /// Advanced: install on this computer (only while running from a stick).
    advanced: adw::PreferencesGroup,
    install_btn: gtk4::Button,
    /// Network: opens the Network page (welcome.rs).
    network_btn: gtk4::Button,
    network: adw::ActionRow,
    /// The address phones use, and the Wi-Fi name (Settings > Network).
    net_address: adw::ActionRow,
    net_wifi: adw::ActionRow,
    /// Automatic or a fixed address, DNS servers (ADR 0045).
    net_ip: Rc<network::NetworkUi>,
}

fn main() -> glib::ExitCode {
    alp_crypto::hide::quiet_panics();
    // `alp-screen --web <kind> [--safe]`: Photos or Terminal in their own
    // window process (webproc.rs).
    // An argument that is not text is an unknown one, not a crash.
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if args.first().map(String::as_str) == Some(alp_screen::webview::ARG) {
        let Some(kind) = args
            .get(1)
            .and_then(|k| alp_screen::webview::Kind::parse(k))
        else {
            eprintln!("usage: alp-screen --web gallery|terminal [--safe]");
            return glib::ExitCode::from(2);
        };
        let safe = args.get(2).map(String::as_str) == Some(alp_screen::webview::SAFE_ARG);
        return webproc::main(kind, safe);
    }
    // `alp-screen --warm`: behind the loading screen (alp-screen-warm.service).
    let warm = args.first().map(String::as_str) == Some("--warm");
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(if warm { warm_up } else { build });
    app.run_with_args::<&str>(&[])
}

/// The lock screen, where the computer spends most of its time (owner,
/// 2026-11-25): the time on top, the status and the facts large in the
/// middle, the sign-in along the bottom, all on the wallpaper.
fn lock_page(texts: &Rc<Texts>) -> (gtk4::Box, LockUi) {
    let clock = gtk4::Label::builder().css_classes(["clock-big"]).build();
    let date = gtk4::Label::builder().css_classes(["date-line"]).build();
    let top = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(2))
        .halign(gtk4::Align::Center)
        .margin_top(style::px(14))
        .margin_bottom(style::px(10))
        .build();
    top.append(&clock);
    top.append(&date);

    // The middle: the status disc and words, then the facts.
    let badge = style::hero_ring("object-select-symbolic", Tone::Ok);
    let status = style::text("", &["title-2", "lock-status"], true);
    status.set_wrap(false);
    let tiles = LockTiles {
        disks: Tile::new(&texts.t("home3.disks.title"), Tone::Ok),
        phones: Tile::new(&texts.t("home3.phones.title"), Tone::Blue),
        hidden: style::text(&texts.t("lock3.hidden"), &["dim-label"], true),
    };
    // The two tiles in one calm row under the status, centred.
    let facts = gtk4::Box::builder()
        .spacing(style::px(14))
        .homogeneous(true)
        .css_classes(["lock-facts"])
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Start)
        .margin_top(style::px(4))
        .build();
    for t in [&tiles.disks, &tiles.phones] {
        t.frame.set_width_request(style::px(220));
        facts.append(&t.frame);
    }
    tiles.hidden.set_visible(false);
    let middle = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(10))
        .valign(gtk4::Align::Center)
        .vexpand(true)
        .css_classes(["on-wallpaper"])
        .build();
    let state = gtk4::Box::builder()
        .spacing(style::px(14))
        .halign(gtk4::Align::Center)
        .build();
    state.append(&badge);
    state.append(&status);
    middle.append(&state);
    middle.append(&facts);
    middle.append(&tiles.hidden);
    // The live network and disk graphs: an advanced view, off unless
    // turned on in Settings > Display ("Show live activity").
    let activity = activity::Activity::new(texts.clone());
    activity.root.set_halign(gtk4::Align::Center);
    activity.root.set_width_request(style::px(560));
    activity.root.set_margin_top(style::px(16));
    activity.root.set_visible(false);
    middle.append(&activity.root);
    // In sp (the default unit), which follows the screen scale by itself;
    // style::px here would count the scale twice.
    let middle = adw::Clamp::builder()
        .maximum_size(1180)
        .tightening_threshold(1180)
        .child(&middle)
        .vexpand(true)
        .margin_start(style::px(32))
        .margin_end(style::px(32))
        .build();

    // The bottom: sign in.
    let avatar = style::icon("system-lock-screen-symbolic", 18);
    avatar.add_css_class("avatar");
    let user = gtk4::Label::builder()
        .label(texts.t("lock.user"))
        .css_classes(["login-name"])
        .build();
    let password = gtk4::PasswordEntry::builder()
        .show_peek_icon(true)
        .width_request(style::px(260))
        .placeholder_text(texts.t("pw.label"))
        .css_classes(["login-field"])
        .valign(gtk4::Align::Center)
        .build();
    password.update_property(&[gtk4::accessible::Property::Label(&texts.t("pw.label"))]);
    let sign_in = gtk4::Button::builder()
        .icon_name("go-next-symbolic")
        .css_classes(["suggested-action", "login-go"])
        .valign(gtk4::Align::Center)
        .build();
    style::name(&sign_in, &texts.t("lock.signin"));
    let bar = gtk4::Box::builder()
        .spacing(style::px(10))
        .halign(gtk4::Align::Center)
        .css_classes(["login-bar"])
        .build();
    bar.append(&avatar);
    bar.append(&user);
    bar.append(&password);
    bar.append(&sign_in);
    let error = style::Note::new("bad", "");
    error.root.set_halign(gtk4::Align::Center);
    let bottom = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(10))
        .margin_bottom(style::px(20))
        .margin_top(style::px(12))
        .css_classes(["login"])
        .build();
    bottom.append(&bar);

    // The facts scroll when the screen is small; the sign-in stays in view.
    let upper = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .build();
    upper.append(&top);
    upper.append(&middle);
    let page = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .build();
    page.append(&style::scroll(&upper));
    page.append(&bottom);
    // The bottom bar of every page, with nothing to press here. A wrong
    // password is told in it: a note above the field moved the whole page
    // (ADR 0083).
    let heat = heat_note(texts);
    let stick = BarNote::stick(texts, &std::rc::Rc::default());
    let foot = note_bar(&heat, &stick, None);
    error.root.add_css_class("in-bar");
    error.root.set_valign(gtk4::Align::Center);
    error
        .label
        .set_natural_wrap_mode(gtk4::NaturalWrapMode::None);
    error.label.set_max_width_chars(60);
    foot.prepend(&error.root);
    page.append(&foot);
    page.add_css_class("lock-page");
    let ui = LockUi {
        clock,
        date,
        status,
        badge,
        password,
        sign_in,
        error,
        heat,
        stick,
        tiles,
        activity: activity.root.clone().upcast(),
    };
    (page, ui)
}

/// "This computer is too hot" for the bottom bar, the one message urgent
/// enough for it (owner's rule, ADR 0083). The bar keeps its height.
fn heat_note(texts: &Texts) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .spacing(style::px(10))
        .valign(gtk4::Align::Center)
        .css_classes(["heat-note"])
        .visible(false)
        .build();
    b.append(&style::glyph(model::HEAT_ICON, Tone::Warn, 26));
    let l = style::text(&texts.t("status.hot.bar"), &[], false);
    // In one line where there is room, and in two at most.
    l.set_natural_wrap_mode(gtk4::NaturalWrapMode::None);
    l.set_max_width_chars(70);
    b.append(&l);
    b
}

/// A message in the middle of the bottom bar with an X, until the person
/// closes it or it is over. Closed in one bar is closed in all of them.
#[derive(Clone)]
struct BarNote {
    root: gtk4::Box,
    closed: std::rc::Rc<std::cell::Cell<bool>>,
}

impl BarNote {
    fn new(
        texts: &Texts,
        icon: &str,
        tone: Tone,
        words: &str,
        closed: &std::rc::Rc<std::cell::Cell<bool>>,
    ) -> Self {
        let root = gtk4::Box::builder()
            .spacing(style::px(10))
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .css_classes(["heat-note", "stick-note"])
            .visible(false)
            .build();
        root.append(&style::glyph(icon, tone, 26));
        let l = style::text(&texts.t(words), &[], false);
        l.set_max_width_chars(54);
        root.append(&l);
        let x = gtk4::Button::builder()
            .child(&style::icon("window-close-symbolic", 20))
            .css_classes(["flat", "circular"])
            .valign(gtk4::Align::Center)
            .tooltip_text(texts.t("common.close"))
            .build();
        x.update_property(&[gtk4::accessible::Property::Label(&texts.t("common.close"))]);
        let (r, c) = (root.downgrade(), closed.clone());
        x.connect_clicked(move |_| {
            c.set(true);
            if let Some(r) = r.upgrade() {
                r.set_visible(false);
            }
        });
        root.append(&x);
        Self {
            root,
            closed: closed.clone(),
        }
    }

    /// "The computer started from the start stick", until the computer starts
    /// again (the owner's decision, ADR 0088).
    fn stick(texts: &Texts, closed: &std::rc::Rc<std::cell::Cell<bool>>) -> Self {
        Self::new(texts, "alp:usb", Tone::Warn, "status.stick.bar", closed)
    }

    /// "The backup disk is not plugged in", over the bottom bar of every
    /// screen (the owner's decision, 2026-12-26, ADR 0092).
    fn disk(texts: &Texts) -> Self {
        let n = Self::new(
            texts,
            "alp:disk",
            Tone::Bad,
            "status.disk.bar",
            &std::rc::Rc::default(),
        );
        n.root.add_css_class("over-bar");
        n.root.set_valign(gtk4::Align::End);
        n.root.set_margin_bottom(style::px(13));
        if let Some(l) = n.words() {
            l.set_natural_wrap_mode(gtk4::NaturalWrapMode::None);
            l.set_max_width_chars(70);
        }
        n
    }

    fn words(&self) -> Option<gtk4::Label> {
        self.root.first_child()?.next_sibling().and_downcast()
    }

    /// `again`: once it is over, the next time is told anew.
    fn show(&self, on: bool, again: bool) {
        if again && !on {
            self.closed.set(false);
        }
        self.root.set_visible(on && !self.closed.get());
    }
}

/// A bottom bar with "too hot" at the start, the start stick's message in
/// the middle and `end`. The messages never push `end` away.
fn note_bar(heat: &gtk4::Box, stick: &BarNote, end: Option<&gtk4::Widget>) -> gtk4::Box {
    let row = gtk4::CenterBox::builder().shrink_center_last(false).build();
    row.set_start_widget(Some(heat));
    row.set_center_widget(Some(&stick.root));
    row.set_end_widget(end);
    if let Some(e) = end {
        e.set_valign(gtk4::Align::Center);
    }
    let bar = style::foot_bar(row.upcast_ref());
    // As wide as its lines need, or the bar could not centre it; set last,
    // because a bottom bar asks for one long line.
    if let Some(l) = stick.words() {
        l.set_natural_wrap_mode(gtk4::NaturalWrapMode::Word);
    }
    bar
}

/// Draw the orange banners from the message list. The rows are copied
/// first so no borrow of the list is held while GTK runs (Close borrows it).
fn draw_alerts(ui: &Ui) {
    let rows: Vec<alp_screen::set::Msg> = ui
        .errs
        .borrow()
        .lock_alerts()
        .into_iter()
        .cloned()
        .collect();
    ui.lock_alert.update(&rows, false);
    ui.home_alert.update(&rows, true);
    ui.status.sync_asks();
}

/// Text size, style and screen scale, before any page is built (the main
/// screen and the web windows alike).
fn plain_look() {
    // Without a desktop (cage has no settings service) GTK may report no
    // text DPI (-1); libadwaita then turns every size given in text units
    // into zero and squeezes its columns to their narrowest. Use the
    // standard 96 DPI, which GTK stores times 1024.
    if let Some(st) = gtk4::Settings::default()
        && st.gtk_xft_dpi() <= 0
    {
        st.set_gtk_xft_dpi(96 * 1024);
    }
    style::install(&style::Theme::DEFAULT);
}

pub(crate) fn prepare_look(client: &Arc<Client>) {
    plain_look();
    // The size of text and controls is known before the pages are built, so
    // every gap and size starts right (alpd answers at once; a slow alpd
    // is not waited for longer than a moment).
    let (c, (stx, srx)) = (client.clone(), mpsc::channel::<Value>());
    std::thread::spawn(move || {
        if let Ok(w) = c.get("live/state") {
            let _ = stx.send(w);
        }
    });
    if let Ok(w) = srx.recv_timeout(Duration::from_millis(1500)) {
        display::apply_scale(&w);
    }
}

/// Draws the sign-in page once on a display that nobody sees, and ends
/// (ADR 0075). Reading GTK, WebKit, the fonts and the pictures from a USB
/// stick takes seconds; done here, the loading screen covers them, and the
/// real screen then finds them in memory. Nothing works on this page, and
/// alpd is not asked for anything: to it this is no screen.
fn warm_up(app: &adw::Application) {
    plain_look();
    let texts = Rc::new(Texts::load(Path::new(i18n::DIR), "en"));
    style::explain_with(&texts);
    let (page, _lock) = lock_page(&texts);
    let win = adw::ApplicationWindow::builder()
        .application(app)
        .content(&page)
        .fullscreened(true)
        .build();
    let (frames, a) = (Cell::new(0), app.clone());
    win.add_tick_callback(move |_, _| {
        frames.set(frames.get() + 1);
        if frames.get() < 3 {
            return glib::ControlFlow::Continue;
        }
        println!("ALP-OS: the screen's parts are in memory");
        a.quit();
        glib::ControlFlow::Break
    });
    win.present();
}

fn build(app: &adw::Application) {
    let client = Arc::new(Client::default());
    prepare_look(&client);
    let texts = Rc::new(Texts::load(Path::new(i18n::DIR), "en"));
    style::explain_with(&texts);
    let (tx, rx) = mpsc::channel::<Msg>();

    let (lock_page, lock) = lock_page(&texts);

    // Home page.
    let home = HomeUi {
        photos_btn: style::button(
            "image-x-generic-symbolic",
            &texts.t("home.gallery"),
            &["suggested-action", "pill", "light-btn"],
        ),
    };
    let lock_btn = style::forward_button("alp:lockC", &texts.t("home.lock"));
    let tiles = home3::Home3::new(&texts);

    // Not homogeneous in height: the tallest page (Settings, Home) must
    // not set the minimum height of the window, or a setup page on a
    // 1366 x 768 screen runs off the bottom (UX gate 0.2.89 pass 3). The
    // same for the width: the widest page (Files, the disk cards) must not
    // push a setup page's "Continue" off the right edge at large text.
    let stack = gtk4::Stack::builder()
        .transition_type(gtk4::StackTransitionType::Crossfade)
        .transition_duration(150)
        .vhomogeneous(false)
        .hhomogeneous(false)
        .vexpand(true)
        .build();
    let ctx = dialogs::Ctx {
        texts: texts.clone(),
        client: client.clone(),
        stack: stack.clone(),
        tx: tx.clone(),
        open_settings: Rc::new(RefCell::new(None)),
        local: Rc::new(Cell::new(alp_screen::set::LocalPrefs::load(
            &alp_screen::set::prefs_path(),
        ))),
        note: Rc::new(style::Note::new("bad", "")),
        errs: Rc::new(RefCell::new(alp_screen::set::ErrLog::default())),
        open: Rc::default(),
    };
    let reminders = messages::Reminders::new(&ctx);
    let msgs = messages::MessagesUi::new(&ctx);
    let log = msglog::MsgLogUi::new(&ctx);
    let syslog = syslog::SysLogUi::new(&ctx);
    let fileman = fileman::FileManUi::new(&ctx);
    // Orange "important change" rows (flow 0.2.88): shown on the sign-in
    // page without Close, and in Home's status window with Close (only a signed-in owner
    // may close them; security review of "replace recovery words").
    let lock_alert = lockalert::LockAlert::new(&ctx);
    let home_alert = lockalert::LockAlert::new(&ctx);
    let (home_scroll, home_room) = home_layout(&tiles);
    let setup_ui = setup::SetupUi::new(
        texts.clone(),
        client.clone(),
        tx.clone(),
        &stack,
        ctx.open.clone(),
    );
    let (settings_page, set) = settings_page(&ctx, &setup_ui);
    let inst = install::InstallUi::new(texts.clone(), client.clone(), tx.clone(), &stack);
    let where_ = where_page::WhereUi::new(
        texts.clone(),
        client.clone(),
        tx.clone(),
        &stack,
        setup_ui.setup_pw.clone(),
    );
    let pair = pairing::PairUi::new(
        texts.clone(),
        client.clone(),
        tx.clone(),
        &stack,
        ctx.open.clone(),
    );
    {
        let p = pair.clone();
        set.phones.connect_phone.connect_clicked(move |_| p.open());
    }
    // Remote access on the QR page, after choosing the ALPArchive app
    // (ADR 0033; owner 2026-12-30).
    pair.remote_slot.append(&set.phones.pair_remote.root);
    {
        let p = pair.clone();
        set.phones.pair_remote.on_saved(move || p.remote_changed());
    }
    let start = welcome::StartUi::new(texts.clone(), client.clone(), tx.clone(), &stack);
    start.set_ctx(ctx.clone());
    {
        let p = pair.clone();
        setup_ui.phone_connect.connect_clicked(move |_| p.open());
    }

    // The neutral page: shown until alpd has answered once, so the sign-in
    // page never flashes before first setup (owner, 0.2.92).
    let wait_label = style::text("", &["title-2", "on-wallpaper"], true);
    let wait_page = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .build();
    wait_page.append(&wait_label);
    stack.add_named(&wait_page, Some(alp_screen::bootpage::WAIT));
    // Home's photo is the lock screen's too (owner 2026-12-24).
    let wall = display::wallpaper::Wallpaper::new(&ctx);
    let lock_page = wall.behind(&lock_page);
    lock_alert.on_lock(&lock_page);
    stack.add_named(&lock_page, Some("lock"));
    // Scrolls when the screen is small for the text size (1366 x 768 at
    // 125%: the bottom buttons must stay reachable, UX gate 0.2.89).
    home_scroll.add_css_class("home-scroll");
    let home_bars = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .build();
    let behind = wall.behind(&home_scroll);
    behind.set_vexpand(true);
    let status = status_window::StatusWin::new(&texts, &behind, &home_room);
    status.add_ask(home_alert.widget());
    status.add_ask(&reminders.root);
    let search = search_page::SearchNote::new(&ctx);
    status.add_entry(&search.root);
    home_bars.append(&behind);
    let home_heat = heat_note(&texts);
    let away = BarNote::disk(&texts);
    let home_stick = BarNote::stick(&texts, &lock.stick.closed);
    let home_foot = note_bar(&home_heat, &home_stick, Some(lock_btn.upcast_ref()));
    home_bars.append(&home_foot);
    style::settle(&home_bars);
    stack.add_named(&home_bars, Some("home"));
    stack.add_named(&settings_page, Some("settings"));
    let gallery = photos::PhotosUi::new(&texts);
    stack.add_named(&gallery.page, Some("gallery"));
    let saver = saver::SaverUi::new(&texts);
    stack.add_named(&saver.page, Some("saver"));
    // Start on the neutral page, not the sign-in page: the first answer from
    // alpd decides (first setup, sign-in or home). `bootpage::first(None)`.
    stack.set_visible_child_name(alp_screen::bootpage::WAIT);

    let bar = topbar::TopBar::new(&texts);
    let power = power::PowerUi::new(texts.clone(), client.clone(), tx.clone(), &stack);
    let ui = Rc::new(Ui {
        texts,
        client: client.clone(),
        tx: tx.clone(),
        stack: stack.clone(),
        bar,
        last_bar: RefCell::new(None),
        open: ctx.open.clone(),
        in_setup: Cell::new(false),
        wait_label,
        seen_state: Cell::new(false),
        lock,
        home,
        gallery_url: RefCell::new(None),
        gallery_stuck: Cell::new(false),
        gallery_why: RefCell::new(String::new()),
        gallery_awaited: Cell::new(false),
        gallery: gallery.clone(),
        tiles,
        status,
        files3: files3::FilesUi::new(&ctx, {
            let s = stack.clone();
            move || s.set_visible_child_name("home")
        }),
        inst: inst.clone(),
        power,
        where_: where_.clone(),
        pair,
        setup: setup_ui,
        start: start.clone(),
        set,
        saver,
        msgs,
        log,
        syslog,
        fileman,
        home_heat,
        home_stick,
        away,
        lock_alert,
        home_alert,
        reminders,
        search,
        errs: ctx.errs.clone(),
        local: ctx.local.clone(),
        last_touch: Cell::new(std::time::Instant::now()),
        last_ping: Cell::new(std::time::Instant::now()),
        idle_secs: Cell::new(300),
        zone: RefCell::new(None),
    });
    // Install from the stick: chosen in the first setup; here only under
    // Settings > Advanced, for testing (owner, 2026-11-25).
    {
        let i = inst.clone();
        *ui.setup.open_install.borrow_mut() = Some(Rc::new(move || i.open_setup()));
        // Back from the install choice in the setup: the time zone step.
        let st = start.clone();
        *ui.inst.back.borrow_mut() = Some(Box::new(move || st.back_to_zone()));
        // Back from the protect step: the place step, or the time zone.
        let (st, i) = (start.clone(), inst.clone());
        *ui.setup.back.borrow_mut() = Some(Rc::new(move |place| {
            if place {
                i.open_setup();
            } else {
                st.back_to_zone();
            }
        }));
        let st = start.clone();
        ui.set
            .network_btn
            .connect_clicked(move |_| st.open_network(true));
        let st = start.clone();
        ui.set
            .time
            .zone_btn
            .connect_clicked(move |_| st.open_zone(true));
    }
    // Running from the stick (owner 2026-11-29): keeping it asks no disk
    // in the place step; the archive's place comes after the password, on
    // the Where page.
    {
        let s = ui.setup.clone();
        let (w, inst_w) = (ui.where_.clone(), Rc::downgrade(&ui.inst));
        *ui.inst.on_keep.borrow_mut() = Some(Box::new(move || {
            let way = inst_w.upgrade().map(|i| i.way());
            w.set_portable(way == Some(install::Way::Portable));
            s.keep_stick()
        }));
        // Setup v3 (ADR 0034): installing; every question is asked before
        // anything is erased (system disk, password, photos, encrypt).
        let s = ui.setup.clone();
        *ui.inst.on_system_pick.borrow_mut() = Some(Rc::new(move |d| s.install_picked(d)));
        let i = inst.clone();
        *ui.setup.show_install_photos.borrow_mut() = Some(Rc::new(move |d| i.open_setup_photos(d)));
        let i = inst.clone();
        let u = ui.clone();
        *ui.setup.open_early.borrow_mut() = Some(Rc::new(move |j| {
            use setup::Jump;
            match j {
                Jump::Welcome => u.start.back_to_welcome(),
                Jump::Network => u.start.back_to_network(),
                Jump::Zone => u.start.back_to_zone(),
                Jump::Place => u.inst.open_setup(),
            }
        }));
        *ui.setup.back_to_system.borrow_mut() = Some(Rc::new(move || i.back_to_system()));
        let w = where_.clone();
        *ui.setup.show_where.borrow_mut() = Some(Box::new(move |step| {
            if let model::setup::Step::Where {
                failed,
                skipped,
                locked,
            } = step
            {
                w.show_step(*locked, failed.as_deref(), skipped);
            }
        }));
        // 0.2.87 order (owner, 2026-12-01): password, then the photos'
        // place, then encrypt or keep open; the password is sent last and
        // the picked place is made right after it.
        let w = where_.clone();
        *ui.setup.show_where_pre.borrow_mut() = Some(Rc::new(move |no_pw| w.show_pre(no_pw)));
        let s = ui.setup.clone();
        *where_.on_pick.borrow_mut() = Some(Box::new(move |p| s.picked(p)));
        let s = ui.setup.clone();
        *where_.on_applied.borrow_mut() = Some(Box::new(move |ok| s.pick_applied(ok)));
        let w = where_.clone();
        *ui.setup.on_forget.borrow_mut() = Some(Box::new(move || w.reset_copy()));
        let (w, i) = (where_.clone(), inst.clone());
        *ui.setup.after_password.borrow_mut() = Some(Box::new(move |p| match p {
            Some(where_page::Pick::Folder(id, _, _)) => w.create_picked(&id),
            // Confirmed on the "Ready to set up" page: planned again and
            // erased at once (the install confirm page only when a disk
            // changed meanwhile). Two disks: the second copy (a mirror).
            // The old Where list is the Live way: never an internal disk
            // (the installer refuses one; owner 2026-12-17).
            Some(where_page::Pick::Erase(e, _)) => i.erase_picked(&e, Some(false)),
            // 0.3 stick cards: the delete (if any) was confirmed in the
            // wizard; the plan is checked again before anything starts.
            Some(where_page::Pick::Card(c)) if c.reopen => i.reopen_picked(&c),
            Some(where_page::Pick::Card(c)) => i.erase_card(&c),
            Some(where_page::Pick::Later) => w.skip_picked(),
            // Installed (ADR 0032): the disks confirmed before the password.
            Some(where_page::Pick::Disks(d)) => i.start_first(&d),
            None => {}
        }));
        // Installed, first start: where the photos are kept, on the
        // install pages (`true`: before the password is sent).
        let i = inst.clone();
        *ui.setup.show_disks.borrow_mut() = Some(Rc::new(move |pre| i.open_first(pre)));
        // 0.3 stick cards: the pick goes to the password step; Back from
        // there opens the cards again.
        let s = ui.setup.clone();
        *ui.inst.on_stick_pick.borrow_mut() = Some(Box::new(move |p| s.stick_picked(p)));
        let i = inst.clone();
        *ui.setup.back_to_cards.borrow_mut() = Some(Rc::new(move || i.back_to_stick_cards()));
        let i = inst.clone();
        *ui.setup.open_ways.borrow_mut() =
            Some(Rc::new(move |locked| i.open_ways_after_password(locked)));
        let s = ui.setup.clone();
        *ui.inst.on_first_pick.borrow_mut() =
            Some(Box::new(move |p| s.picked(p.map(where_page::Pick::Disks))));
        let w = where_.clone();
        *ui.inst.back_pool.borrow_mut() = Some(Box::new(move || w.back_here()));
        // The disk chosen could not be erased and prepared: the Where page
        // again with the reason (the password is saved already).
        let s = ui.setup.clone();
        *ui.inst.on_erase_started.borrow_mut() = Some(Box::new(move || s.erase_started()));
        let (w, s, i) = (where_.clone(), ui.setup.clone(), Rc::downgrade(&inst));
        *ui.inst.on_erase_failed.borrow_mut() = Some(Box::new(move |why| {
            s.pick_applied(false);
            // A stick card: its cards again with the reason, never the
            // old list (which could make a folder instead).
            match i.upgrade() {
                Some(i) if s.stick_cards() || i.erase_was_card() => i.show_stick_failure(&why),
                _ => w.show_failure(&why),
            }
        }));
        let (i, u) = (inst.clone(), ui.clone());
        *where_.open_pool.borrow_mut() = Some(Box::new(move |from_settings| {
            if from_settings {
                // Erasing disks from Settings: the same password gate as
                // Settings > Advanced (review S5, 2026-11-28).
                let i = i.clone();
                u.set.adv.ask(&u.stack, move || i.open_pool());
            } else {
                i.open_pool();
            }
        }));
        let st = stack.clone();
        *where_.on_done.borrow_mut() =
            Some(Box::new(move || st.set_visible_child_name("settings")));
    }
    {
        let (i, u) = (inst.clone(), ui.clone());
        ui.set.disk.resume.connect_clicked(move |_| {
            if u.where_.on_stick() {
                // On the stick: the Where page (nothing is erased there;
                // its pool choice asks the password).
                u.where_.open_standalone();
            } else if u.set.can_install.get() {
                // The install pages can erase disks: the same password
                // gate as Settings > Advanced (review S5, 2026-11-28).
                let i = i.clone();
                u.set.adv.ask(&u.stack, move || i.open());
            } else {
                u.set.note.say(
                    "warn",
                    &setup::text(
                        &u.texts,
                        "rem.where.d",
                        "Plug in an external disk or USB stick.",
                    ),
                );
            }
        });
    }
    ui.set.install_btn.connect_clicked(move |_| inst.open());
    {
        let u = ui.clone();
        ui.bar.home.connect_clicked(move |_| {
            u.gallery.hide();
            u.stack.set_visible_child_name("home");
        });
        // The bell (demo 0.28): Settings > Notifications and logs once
        // signed in after setup; else the message list over the page.
        let u = ui.clone();
        ui.bar.errors.connect_clicked(move |b| {
            if u.open.get() && !u.in_setup.get() {
                u.gallery.hide();
                u.set.notes.open();
            } else {
                u.msgs.toggle(b);
            }
        });
        // The light/dark switch (owner OK 2026-12-22, demo 0.28): at once
        // on the screen, then kept by alpd (`ui_dark`); if alpd cannot keep
        // it, the look goes back.
        let (u, c) = (ui.clone(), ctx.clone());
        let look = Rc::new(move |on: bool| {
            if !style::set_dark(on) {
                u.bar.show_theme(&u.texts);
                return;
            }
            u.bar.show_theme(&u.texts);
            let (u2, c2) = (u.clone(), c.clone());
            c.post(
                "live/prefs",
                serde_json::json!({ "ui_dark": on }),
                move |res| {
                    display::appearance::kept(&c2, on, res);
                    u2.bar.show_theme(&u2.texts);
                },
            );
        });
        {
            let look = look.clone();
            ui.bar.theme.connect_clicked(move |_| look(!style::dark()));
        }
        // The same switch in the gallery window (owner, 2026-12-23).
        crate::webproc::set_on_look(move |on| look(on));
        let u = ui.clone();
        ui.bar.settings.connect_clicked(move |_| {
            u.gallery.hide();
            u.stack.set_visible_child_name("settings");
        });
        // A done step's dot opens that step again (owner, 2026-12-01),
        // only while nothing is saved or erased ([`style::set_steps_open`]).
        let u = ui.clone();
        style::set_step_jump(
            Rc::new(move |n| {
                use setup::Jump;
                match u.setup.jump(n) {
                    Some(Jump::Welcome) => u.start.back_to_welcome(),
                    Some(Jump::Network) => u.start.back_to_network(),
                    Some(Jump::Zone) => u.start.back_to_zone(),
                    Some(Jump::Place) => u.inst.open_setup(),
                    None => {}
                }
            }),
            &ui.texts.t("setup.step.back"),
        );
        // The status icons open their settings (owner, 2026-12-01).
        for (btn, cat) in [
            (&ui.bar.net_btn, "network"),
            (&ui.bar.clock_btn, "time"),
            (&ui.bar.battery_btn, "power"),
        ] {
            let (u, c) = (ui.clone(), ctx.clone());
            btn.connect_clicked(move |_| {
                u.gallery.hide();
                c.back_to(cat);
            });
        }
        let u = ui.clone();
        stack.connect_visible_child_name_notify(move |s| {
            redraw_bar(&u);
            // The keyboard must not stay in a field of the page that went
            // away (the password after signing in): Tab did nothing then.
            if let (Some(w), Some(page)) =
                (s.root().and_downcast::<gtk4::Window>(), s.visible_child())
                && gtk4::prelude::GtkWindowExt::focus(&w)
                    .is_some_and(|f| f.is_ancestor(s) && !f.is_ancestor(&page))
            {
                gtk4::prelude::GtkWindowExt::set_focus(&w, None::<&gtk4::Widget>);
            }
        });
    }
    {
        let tx = tx.clone();
        let power = move |restart: bool| {
            let _ = tx.send(Msg::PowerStart(restart));
        };
        let t = ui.texts.clone();
        let u = ui.clone();
        ui.bar.power.connect_clicked(move |b| {
            let d = adw::AlertDialog::new(Some(&t.t("power.title")), Some(&t.t("power.sub")));
            d.add_responses(&[
                ("cancel", &t.t("common.cancel")),
                ("restart", &t.t("power.restart.yes")),
                ("off", &t.t("power.yes")),
            ]);
            d.set_response_appearance("off", adw::ResponseAppearance::Destructive);
            d.set_default_response(Some("cancel"));
            d.set_close_response("cancel");
            let power = power.clone();
            let u = u.clone();
            d.connect_response(None, move |_, r| match r {
                "restart" => power(true),
                "off" => power(false),
                // Asked from the gallery window: back to it.
                _ => {
                    if u.stack.visible_child_name().as_deref() == Some("gallery") {
                        u.home.photos_btn.emit_clicked();
                    }
                }
            });
            d.present(Some(b));
        });
    }
    // Every home tile and button opens its page (demo 0.28, S13).
    {
        let u = ui.clone();
        let c = ctx.clone();
        ui.tiles.set_on_go(move |g| {
            use alp_screen::home_view::Go;
            match g {
                Go::Gallery => u.home.photos_btn.emit_clicked(),
                Go::RestartGallery => restart_gallery(&c, &u),
                Go::AskGallery => {
                    let t = u.texts.clone();
                    let d = adw::AlertDialog::new(
                        Some(&t.t("restore.ask.title")),
                        Some(&t.t("restore.ask.text")),
                    );
                    // What each answer does, for those who ask.
                    let more = style::Help::new(
                        &t.t("restore.ask.text.more"),
                        &t.t("restore.ask.text.more"),
                    )
                    .button;
                    more.set_halign(gtk4::Align::Center);
                    d.set_extra_child(Some(&more));
                    d.add_responses(&[
                        ("later", &t.t("common.notnow")),
                        ("no", &t.t("restore.ask.no")),
                        ("yes", &t.t("restore.ask.yes")),
                    ]);
                    d.set_default_response(Some("later"));
                    d.set_close_response("later");
                    let (c, anchor) = (c.clone(), u.stack.clone());
                    let (client, tx) = (u.client.clone(), u.tx.clone());
                    let t2 = t.clone();
                    let answer = Rc::new(move |yes: bool| {
                        let (c2, t, anchor) = (c.clone(), t2.clone(), anchor.clone());
                        let (client, tx) = (client.clone(), tx.clone());
                        c.post("live/gallery/restore", json!({"restore": yes}), move |r| {
                            if let Err(e) = r {
                                let d = adw::AlertDialog::new(Some(&c2.err_text(&e)), None);
                                d.add_responses(&[("ok", &t.t("common.close"))]);
                                d.present(Some(&anchor));
                            }
                            std::thread::spawn(move || {
                                let _ = tx.send(Msg::Read(client.state()));
                            });
                        });
                    });
                    let anchor = u.stack.clone();
                    d.connect_response(None, move |_, r| match r {
                        "yes" => answer(true),
                        // A No cannot be taken back: asked once more.
                        "no" => {
                            let d = adw::AlertDialog::new(
                                Some(&t.t("restore.no.title")),
                                Some(&t.t("restore.no.text")),
                            );
                            d.add_responses(&[
                                ("cancel", &t.t("common.cancel")),
                                ("no", &t.t("restore.ask.no")),
                            ]);
                            d.set_response_appearance("no", adw::ResponseAppearance::Destructive);
                            d.set_default_response(Some("cancel"));
                            d.set_close_response("cancel");
                            let answer = answer.clone();
                            d.connect_response(Some("no"), move |_, _| answer(false));
                            d.present(Some(&anchor));
                        }
                        _ => {}
                    });
                    d.present(Some(&u.stack));
                }
                Go::SaveLog => notes_page::logsave::report_now(&c, &u.stack),
                Go::Files => u.files3.open(),
                Go::AddPhone => u.pair.open(),
                Go::Settings(id) => {
                    let tab = alp_screen::settings_tabs::open(id);
                    c.back_to(tab.id);
                }
            }
        });
        // A message in the status window: Notifications and logs.
        let c = ctx.clone();
        ui.status.set_on_notes(move || c.back_to("notes"));
    }
    {
        // The gallery window's own Home button.
        let u = ui.clone();
        ui.gallery
            .set_on_home(move || u.stack.set_visible_child_name("home"));
        let u = ui.clone();
        ui.gallery
            .set_on_secret(move || u.files3.open_secret_from_gallery());
        // Upload in the gallery window: Files' import page (demo 0.36).
        ui.gallery.set_on_upload(import_page::open_from_gallery);
        let c = ctx.clone();
        ui.gallery.set_on_search(move || c.back_to("gallery"));
        // The gallery window's other top bar buttons: what they do here.
        let u = ui.clone();
        ui.gallery.set_on_bar(move |p| {
            use alp_screen::webview::BarPress;
            let b = match p {
                BarPress::Settings => &u.bar.settings,
                BarPress::Power => &u.bar.power,
                BarPress::Bell => &u.bar.errors,
                BarPress::Network => &u.bar.net_btn,
                BarPress::Battery => &u.bar.battery_btn,
                BarPress::Clock => &u.bar.clock_btn,
            };
            b.emit_clicked();
        });
        let u = ui.clone();
        ui.files3
            .set_on_gallery(move || u.home.photos_btn.emit_clicked());
        let u = ui.clone();
        ui.set.display.set_on_best(move || u.files3.open_best());
    }
    {
        // "Restart gallery" (UX strategy 0.2.89): alpd restarts the photo
        // service; the state then shows it starting again.
        let (c, u) = (ctx.clone(), Rc::downgrade(&ui));
        ui.gallery.set_on_restart(move || {
            if let Some(u) = u.upgrade() {
                restart_gallery(&c, &u);
            }
        });
    }
    {
        let (u, client) = (ui.clone(), client.clone());
        ui.home.photos_btn.connect_clicked(move |_| {
            let url = u.gallery_url.borrow().clone();
            match url {
                Some(url) => u.gallery.open(&url, &client),
                None => u
                    .gallery
                    .show_waiting(&u.gallery_why.borrow(), u.gallery_stuck.get()),
            }
            u.stack.set_visible_child_name("gallery");
        });
    }

    {
        let (u, client, tx) = (ui.clone(), client.clone(), tx.clone());
        let send = move || {
            let ui = &u.lock;
            // Enter while the last try is still asked: an empty password.
            if !ui.sign_in.is_sensitive() {
                return;
            }
            let pw = zeroize::Zeroizing::new(ui.password.text().to_string());
            ui.password.set_text("");
            ui.sign_in.set_sensitive(false);
            let (client, tx) = (client.clone(), tx.clone());
            std::thread::spawn(move || {
                // After a restart this also opens the locked index (alpd
                // then unlocks it, as `unlock`): more than the usual 20 s
                // on a slow stick, and longer still when an interrupted
                // encryption is finished first (owner report 0.2.92).
                let r = client.post_slow("live/console/signin", &json!({"password": pw.as_str()}));
                if r.is_ok() {
                    // Home's buttons work only once the state says "open".
                    let _ = tx.send(Msg::Read(client.state()));
                }
                let _ = tx.send(Msg::SignedIn(r));
            });
        };
        let send = Rc::new(send);
        let s2 = send.clone();
        ui.lock.sign_in.connect_clicked(move |_| send());
        ui.lock.password.connect_activate(move |_| s2());
    }
    {
        let (u, client, tx) = (ui.clone(), client.clone(), tx.clone());
        lock_btn.connect_clicked(move |_| {
            u.gallery.close();
            u.setup.close_standalone();
            lock_down(&u);
            let (client, tx) = (client.clone(), tx.clone());
            std::thread::spawn(move || {
                let _ = client.post("live/console/lock", &json!({}));
                client.forget();
                let _ = tx.send(Msg::Read(client.state()));
            });
        });
    }

    // State polling on a worker thread.
    {
        let (client, tx) = (client.clone(), tx.clone());
        std::thread::spawn(move || {
            loop {
                if tx.send(Msg::Read(client.state())).is_err() {
                    break;
                }
                std::thread::sleep(POLL);
            }
        });
    }

    // Results back on the main loop.
    {
        let ui = ui.clone();
        glib::timeout_add_local(Duration::from_millis(100), move || {
            let mut next = rx.try_recv().ok();
            while let Some(m) = next.take() {
                next = rx.try_recv().ok();
                // Two states in a row after a pause: only the newer one.
                if let (Msg::Read(old), Some(Msg::Read(new))) = (&m, &next)
                    && old.replaced_by(new)
                {
                    continue;
                }
                handle(&ui, m);
            }
            glib::ControlFlow::Continue
        });
    }

    let in_use;
    // Any touch, key or movement: the screen is in use (the photo frame
    // ends, alpd is told now and then so its own idle lock waits).
    {
        let touch = {
            let u = ui.clone();
            move || touch(&u)
        };
        let touch = Rc::new(touch);
        let key = gtk4::EventControllerKey::new();
        key.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let t = touch.clone();
        key.connect_key_pressed(move |_, _, _, _| {
            t();
            glib::Propagation::Proceed
        });
        let motion = gtk4::EventControllerMotion::new();
        motion.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let t = touch.clone();
        motion.connect_motion(move |_, _, _| t());
        let click = gtk4::GestureClick::new();
        click.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let t = touch.clone();
        click.connect_pressed(move |g, _, _, _| {
            g.set_state(gtk4::EventSequenceState::None);
            t();
        });
        let scroll = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::BOTH_AXES);
        scroll.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let t = touch.clone();
        scroll.connect_scroll(move |_, _, _| {
            t();
            glib::Propagation::Proceed
        });
        in_use = (key, motion, click, scroll);
        // The photo frame starts when the screen was not used for the lock time.
        let u = ui.clone();
        glib::timeout_add_seconds_local(2, move || {
            // Use of the Photos or Terminal window counts as use.
            if u.gallery.take_touched() | u.set.adv.take_touched() {
                crate::touch(&u);
            }
            // Signed out (lock, photo frame): no terminal window stays
            // over the lock screen.
            if !u.open.get() {
                u.set.adv.close_windows();
            }
            check_saver(&u);
            test_press(&u);
            glib::ControlFlow::Continue
        });
    }

    // The top bar above every page.
    let shell = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .build();
    shell.append(&ui.bar.root);
    shell.append(&stack);
    // On the bar and the page: using only the bar counts too.
    shell.add_controller(in_use.0);
    shell.add_controller(in_use.1);
    shell.add_controller(in_use.2);
    shell.add_controller(in_use.3);
    // The terminal windows float over every page (ADR 0047).
    let over = gtk4::Overlay::new();
    over.set_child(Some(&shell));
    ui.set.adv.attach_windows(&over);
    ui.inst.cover_all(&over);
    over.add_overlay(&ui.away.root);
    // A wrong password is told in the lock page's bar, and comes first.
    let seen = |on: bool| {
        let away = ui.away.root.downgrade();
        move |_: &gtk4::Box| {
            if let Some(a) = away.upgrade() {
                a.set_opacity(if on { 1.0 } else { 0.0 });
                a.set_can_target(on);
            }
        }
    };
    ui.lock.error.root.connect_map(seen(false));
    ui.lock.error.root.connect_unmap(seen(true));
    // Ctrl+Alt+R (demo 0.36): over everything else.
    {
        let c = ctx.clone();
        let u = ui.clone();
        refresh::attach(
            &ui.texts,
            &over,
            move || c.refresh(),
            move || {
                let u = u.clone();
                (u.open.get() && !u.in_setup.get())
                    .then(|| Rc::new(move || u.power.start(true)) as Rc<dyn Fn()>)
            },
        );
    }
    let win = adw::ApplicationWindow::builder()
        .application(app)
        .content(&over)
        .default_width(1280)
        .default_height(800)
        .css_classes(["alp"])
        .build();
    win.fullscreen();
    // Ctrl+Alt+Shift+T: the maintenance terminal (ADR 0043, ADR 0047), a
    // window over the screen, only on a signed-in screen after setup; it
    // asks the ALP-OS Password, or brings the open window to the front.
    {
        let key = gtk4::EventControllerKey::new();
        key.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let (u, client) = (ui.clone(), client.clone());
        key.connect_key_pressed(move |_, k, code, mods| {
            use gtk4::gdk::ModifierType as M;
            let held = |m: M| mods.contains(m);
            let other = mods.intersects(M::SUPER_MASK | M::HYPER_MASK | M::META_MASK);
            let letter = k.to_lower().to_unicode();
            if refresh::keys(letter, held(M::CONTROL_MASK), held(M::ALT_MASK), other) {
                refresh::press();
                return glib::Propagation::Stop;
            }
            if alp_screen::set::admin_shell_keys(
                letter,
                code,
                held(M::CONTROL_MASK),
                held(M::ALT_MASK),
                held(M::SHIFT_MASK),
                other,
            ) && u.open.get()
                && !u.in_setup.get()
            {
                u.set.adv.admin_shell();
                return glib::Propagation::Stop;
            }
            // Ctrl+Alt+F2: the maintenance login on tty2 (ADR 0047), on
            // any page, signed in or not (that login asks admin's
            // password). alpd switches, as root: cage's own switch is
            // refused by logind (no polkit), so cage runs without -s.
            if alp_screen::set::maintenance_login_keys(
                k.name().as_deref(),
                code,
                held(M::CONTROL_MASK),
                held(M::ALT_MASK),
                other,
            ) {
                let client = client.clone();
                std::thread::spawn(move || {
                    if let Err(e) = client.post("live/console/tty2", &json!({})) {
                        eprintln!("alp-screen: the maintenance login (tty2): {}", e.message);
                    }
                });
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        win.add_controller(key);
    }
    if alp_screen::awaiting::KEYBOARD_WALK {
        keynav::watch(&win, &over, &stack);
    }
    // ALP_SCREEN_MEASURE=1: print the smallest width of the window and of
    // every page, then quit without showing a window (a page wider than a
    // 1280 px screen pushes the whole window off a small laptop screen; UX
    // review 2026-11-29; checked by T-SCREEN-01). ALP_SCREEN_MEASURE=<page>
    // also lists that page's widest widgets.
    if std::env::var_os("ALP_SCREEN_MEASURE").is_some() {
        let (min, _, _, _) = shell.measure(gtk4::Orientation::Horizontal, -1);
        println!("MIN-WIDTH window {min}");
        let mut c = stack.first_child();
        while let Some(w) = c {
            let page = stack.page(&w);
            let (m, _, _, _) = w.measure(gtk4::Orientation::Horizontal, -1);
            println!(
                "MIN-WIDTH {} {m}",
                page.name().map(|s| s.to_string()).unwrap_or_default()
            );
            if std::env::var("ALP_SCREEN_MEASURE").as_deref()
                == Ok(page.name().as_deref().unwrap_or("-"))
            {
                fn walk(w: &gtk4::Widget, depth: usize) {
                    let (m, _, _, _) = w.measure(gtk4::Orientation::Horizontal, -1);
                    if m > 500 {
                        let extra = w
                            .downcast_ref::<gtk4::Label>()
                            .map(|l| l.label().to_string())
                            .unwrap_or_default();
                        println!("{:depth$}{} {m} {extra}", "", w.type_().name());
                        let mut c = w.first_child();
                        while let Some(x) = c {
                            walk(&x, depth + 1);
                            c = x.next_sibling();
                        }
                    }
                }
                walk(&w, 0);
            }
            c = w.next_sibling();
        }
        std::process::exit(0);
    }
    // The same once alpd has answered, with what the page shows then:
    // `MIN-WIDTH live <needed> of <screen>`, and what is too wide.
    if std::env::var_os("ALP_SCREEN_MEASURE_LIVE").is_some() {
        let (shell, stack) = (shell.clone(), stack.clone());
        // The page to look at, once the state is there.
        let go = std::env::var("ALP_SCREEN_MEASURE_LIVE").unwrap_or_default();
        let to = stack.clone();
        glib::timeout_add_seconds_local_once(3, move || {
            if to.child_by_name(&go).is_some() {
                to.set_visible_child_name(&go);
            }
        });
        glib::timeout_add_seconds_local_once(5, move || {
            let room = shell.width();
            let (min, ..) = shell.measure(gtk4::Orientation::Horizontal, -1);
            let page = stack.visible_child_name().unwrap_or_default();
            println!("MIN-WIDTH live {page} {min} of {}", style::screen_size().0);
            // Every page as it is now, the ones not filled in yet too.
            let mut c = stack.first_child();
            while let Some(p) = c {
                let (m, ..) = p.measure(gtk4::Orientation::Horizontal, -1);
                println!(
                    "MIN-WIDTH page {} {m}",
                    stack.page(&p).name().unwrap_or_default()
                );
                c = p.next_sibling();
            }
            fn walk(w: &gtk4::Widget, room: i32, depth: usize) {
                let (m, ..) = w.measure(gtk4::Orientation::Horizontal, -1);
                if m <= room {
                    return;
                }
                let page = w
                    .parent()
                    .and_downcast::<gtk4::Stack>()
                    .and_then(|s| s.page(w).name())
                    .unwrap_or_default();
                let class = w.type_().name();
                println!("{:depth$}{class} {:?} {page} {m}", "", w.css_classes());
                let mut c = w.first_child();
                while let Some(x) = c {
                    walk(&x, room, depth + 1);
                    c = x.next_sibling();
                }
            }
            walk(shell.upcast_ref(), room.min(style::screen_size().0) / 2, 0);
            std::process::exit(0);
        });
    }
    win.present();
}

/// alpd restarts the photo service; a no is told, and the state shows the
/// rest.
fn restart_gallery(ctx: &dialogs::Ctx, ui: &Rc<Ui>) {
    let (c, u) = (ctx.clone(), ui.clone());
    ctx.post("live/gallery/restart", json!({}), move |r| {
        u.gallery.restart_answered();
        if let Err(e) = r {
            let d = adw::AlertDialog::new(Some(&c.err_text(&e)), None);
            d.add_responses(&[("ok", &u.texts.t("common.close"))]);
            d.present(Some(&u.stack));
        }
        c.refresh();
    });
}

/// The screen is in use.
fn touch(ui: &Rc<Ui>) {
    let now = std::time::Instant::now();
    ui.last_touch.set(now);
    if ui.saver.running() {
        // Ends the photo frame; the lock screen is underneath.
        ui.saver.stop();
        ui.stack
            .set_visible_child_name(if ui.open.get() { "home" } else { "lock" });
        ui.lock.password.grab_focus();
        return;
    }
    if ui.open.get() && now.duration_since(ui.last_ping.get()) > Duration::from_secs(30) {
        ui.last_ping.set(now);
        let c = ui.client.clone();
        std::thread::spawn(move || {
            let _ = c.post("live/console/activity", &json!({}));
        });
    }
}

/// Starts the photo frame (and locks) when the switch is on and the screen
/// was not used for the lock time. The gallery waits at least 30 minutes.
fn check_saver(ui: &Rc<Ui>) {
    // While the maintenance terminal runs (ADR 0043, ADR 0047), alpd
    // decides when the console locks (it watches typing in its window,
    // also while the window is hidden).
    // So it does while the file manager is over the screen (ADR 0085).
    if ui.set.adv.admin_shell_running() || ui.fileman.is_running() {
        ui.last_touch.set(std::time::Instant::now());
        return;
    }
    let setup = ui.in_setup.get() && !ui.setup.is_standalone();
    if !ui.local.get().saver || !ui.open.get() || setup || ui.saver.running() {
        return;
    }
    let page = ui.stack.visible_child_name().unwrap_or_default();
    let idle = ui.last_touch.get().elapsed().as_secs();
    if !alp_screen::set::idle_over(ui.idle_secs.get(), idle, page == "gallery") {
        return;
    }
    ui.gallery.close();
    ui.setup.close_standalone();
    lock_down(ui);
    let (c, tx) = (ui.client.clone(), ui.tx.clone());
    std::thread::spawn(move || {
        let _ = c.post("live/console/lock", &json!({}));
        c.forget();
        let _ = tx.send(Msg::Read(c.state()));
    });
    ui.saver.start(ui.zone.borrow().clone());
    ui.stack.set_visible_child_name("saver");
}

/// VM tests only (T-SCREEN-02): presses asked through a file, when the
/// unit was given `ALP_SCREEN_TEST_PRESS=<file>` by a test's drop-in (the
/// image never sets it). The same buttons a person presses.
fn test_press(ui: &Rc<Ui>) {
    use alp_screen::webview::{TEST_HOOK_ENV, TestPress, parse_test_press};
    let Some(path) = std::env::var_os(TEST_HOOK_ENV) else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let _ = std::fs::remove_file(&path);
    let press = parse_test_press(&text);
    match press.clone() {
        Some(TestPress::SignIn(pw)) => {
            ui.lock.password.set_text(&pw);
            ui.lock.sign_in.emit_clicked();
        }
        Some(TestPress::Photos) => ui.home.photos_btn.emit_clicked(),
        Some(TestPress::Home) => ui.bar.home.emit_clicked(),
        Some(TestPress::Terminal(pw)) => ui.set.adv.open_terminal_with(pw),
        Some(TestPress::Status) => {}
        Some(TestPress::Dialog) => adw::Dialog::new().present(Some(&ui.stack)),
        Some(TestPress::Next) => setup_press(ui, true),
        Some(TestPress::Back) => setup_press(ui, false),
        None => eprintln!("alp-screen: test press not understood"),
    }
    // What the screen shows now, for the test to print (never a password).
    let word = match press {
        Some(TestPress::SignIn(_)) => "signin",
        Some(TestPress::Photos) => "photos",
        Some(TestPress::Home) => "home",
        Some(TestPress::Terminal(_)) => "terminal",
        Some(TestPress::Status) => "status",
        Some(TestPress::Dialog) => "dialog",
        Some(TestPress::Next) => "next",
        Some(TestPress::Back) => "back",
        None => "unknown",
    };
    let status = format!(
        "press={word} page={} open={} setup={} gallery-url={} photos-button={} gallery-window={} terminal-window={} terminal-answer={} dialogs={}\n",
        ui.stack.visible_child_name().unwrap_or_default(),
        ui.open.get(),
        ui.in_setup.get(),
        ui.gallery_url.borrow().is_some(),
        ui.home.photos_btn.is_visible(),
        ui.gallery.running(),
        ui.set.adv.terminal_running(),
        ui.set.adv.last_terminal_answer(),
        window(ui).map_or(0, |w| w.dialogs().n_items()),
    );
    let _ = std::fs::write(
        alp_screen::webview::test_status_path(std::path::Path::new(&path)),
        status,
    );
    eprintln!("alp-screen: test press done");
}

/// VM tests only: Continue or Back on the setup page showing (Welcome,
/// Network, the time zone, the place step), as a person presses them.
fn setup_press(ui: &Rc<Ui>, next: bool) {
    let page = ui.stack.visible_child_name().unwrap_or_default();
    let taken = ui.start.test_press(&page, next) || (page == "install" && ui.inst.test_press(next));
    if !taken {
        eprintln!("alp-screen: test press not possible on {page}");
    }
}

/// What the whole window stands on: the landscape in the setup, else the
/// colour chosen for Home (its windows too) or for the lock screen.
fn show_ground(ui: &Ui, page: &str) {
    let Some(win) = ui.stack.root() else { return };
    let setup = ui.in_setup.get();
    for (class, on) in [
        ("on-lock", !setup && page == "lock"),
        ("on-home", !setup && page != "lock"),
    ] {
        if on {
            win.add_css_class(class);
        } else {
            win.remove_css_class(class);
        }
    }
}

/// Draws the top bar for the page now showing.
fn redraw_bar(ui: &Ui) {
    if let Some(b) = ui.last_bar.borrow().as_ref() {
        let page = ui.stack.visible_child_name().unwrap_or_default();
        ui.bar.root.set_visible(page != "saver");
        show_ground(ui, &page);
        ui.bar
            .show(&ui.texts, b, &page, ui.open.get(), ui.in_setup.get());
        if let Some(w) = ui.stack.visible_child() {
            let acts = ui.in_setup.get() && alp_screen::topbar_layout::act_of(&page).is_some();
            style::steps_in_bar(&w, acts);
        }
    }
}

/// The lock page's clock and date (local time).
fn show_time(ui: &LockUi) {
    if let Ok(now) = welcome::now() {
        if let Ok(s) = now.format("%H:%M") {
            ui.clock.set_label(&s);
        }
        if let Ok(s) = now.format("%A, %e %B") {
            ui.date.set_label(s.replace("  ", " ").trim());
        }
    }
}

fn handle(ui: &Ui, m: Msg) {
    match m {
        Msg::Read(r) => {
            if ui.client.still_true(&r) {
                handle(ui, Msg::State(r.answer));
            }
        }
        Msg::State(Ok(w)) if ui.power.update(&w) => redraw_bar(ui),
        // "Delete everything" erases, then waits for its restart: its page
        // stays in front of the setup and sign-in pages (review S2).
        Msg::State(Ok(w)) if alp_screen::set::reset_running(&w) => show_reset(ui, &w),
        Msg::State(Err(_)) if ui.power.active() => ui.power.gone(),
        Msg::PowerStart(restart) => ui.power.start(restart),
        Msg::Power(r) => ui.power.answer(r),
        Msg::State(Ok(w)) => {
            ui.seen_state.set(true);
            // The size of text and controls applies to every page, also
            // the first-start and sign-in pages.
            display::apply_scale(&w);
            // The password is being saved: alpd opened the new index but
            // its session cookie comes with the answer, so reads say
            // signed out. Nothing reacts (no sign-in page, the answers
            // given stay; laptop report 0.2.93).
            if model::setup::holds_signed_out(&w, ui.setup.pw_save()) {
                return;
            }
            for h in [&ui.home_heat, &ui.lock.heat] {
                h.set_visible(w["system"]["too_hot"] == true);
            }
            for s in [&ui.home_stick, &ui.lock.stick] {
                s.show(w["hardware"]["root_elsewhere"] == true, false);
            }
            ui.away.show(model::disk_away(&w), true);
            let s = Screen::from_state(&w);
            *ui.last_bar.borrow_mut() = Some(model::bar::Bar::from_state(&w));
            {
                let t = ui.texts.clone();
                ui.errs.borrow_mut().sync(&w, dialogs::now(), &|k| t.t(k));
                ui.bar.set_kind_dot(ui.errs.borrow().kind_dot());
                draw_alerts(ui);
                ui.msgs.update(&w);
                ui.files3.update(&w);
                let kept = w["prefs"]["notes_cleared_at"].as_u64().unwrap_or(0);
                if ui.errs.borrow_mut().clear_kept(kept, dialogs::now()) {
                    ui.msgs.changed();
                    ui.set.notes.changed();
                }
                ui.log.set_zone(dialogs::zone_of(&w));
                ui.set.notes.set_zone(dialogs::zone_of(&w));
            }
            let was_open = ui.open.replace(s.open);
            if was_open && !s.open {
                lock_down(ui);
            } else if !was_open && s.open && ui.set.adv.formatting() {
                ui.stack.set_visible_child_name("format");
            }
            // An encrypted archive locked at start has its own text.
            let field = ui.texts.t(s.sign_in_key());
            if ui.lock.password.placeholder_text().as_deref() != Some(field.as_str()) {
                ui.lock.password.set_placeholder_text(Some(&field));
                // Wide enough for the longer name.
                ui.lock
                    .password
                    .set_width_chars(i32::try_from(field.chars().count()).unwrap_or(0));
                ui.lock
                    .password
                    .update_property(&[gtk4::accessible::Property::Label(&field)]);
            }
            ui.idle_secs
                .set(w["console"]["idle_lock_seconds"].as_u64().unwrap_or(300));
            *ui.zone.borrow_mut() = w["prefs"]["time_zone"].as_str().map(str::to_string);
            welcome::set_zone(w["prefs"]["time_zone"].as_str());
            show_time(&ui.lock);
            ui.start.update(&w);
            // First start: Welcome and Network (0.2.6 order), then the
            // install choice and the other setup pages.
            if !s.open {
                // Locked by alpd (idle time): the recovery pages from
                // Settings must not stay over the lock page.
                ui.setup.close_standalone();
            }
            // Done steps open again only before the password is set and
            // while no install or keep-running job exists (nothing saved
            // or erased yet).
            let steps_open = w["lock"]["state"].as_str() == Some("setup")
                && model::install::state(&w).1.is_none();
            if style::set_steps_open(steps_open) {
                ui.start.update(&w);
            }
            let step = model::setup::step_with(&w, ui.setup.kept_stick());
            ui.where_.note_state(&w);
            ui.setup.note_state(&w);
            let early = matches!(
                step,
                Some(model::setup::Step::Place | model::setup::Step::Password)
            );
            if early && model::install::state(&w).1.is_some() {
                ui.start.resume_job();
            }
            let in_setup = (early && ui.start.show()) || ui.setup.show(step.as_ref());
            ui.in_setup.set(in_setup);
            if in_setup {
                // The place step uses the install pages: keep their progress.
                ui.inst.show_job(&model::install::state(&w).1);
                if s.open {
                    ui.pair.show_pending(&model::pairing::pending(&w));
                    // Also the remote-access part on the QR page: it shows only once this has read the
                    // state (it was updated only after setup, so it never
                    // appeared there; owner report 0.2.92).
                    ui.set.phones.update(&w);
                }
                redraw_bar(ui);
                return;
            }
            if s.open {
                // The 0.3 Home (demo 0.28): how things are (in the status
                // window) and the tiles from `home_view`; "Opening" keeps its own words while the
                // archive opens.
                let view = alp_screen::home_view::home_view(
                    &w,
                    dialogs::now(),
                    alp_screen::home_view::Local::default(),
                );
                let warn = view.banner.attention || level_look(s.level).1 != Tone::Ok;
                let (title, line) = if s.opening && !view.banner.attention {
                    let (title, line) = s.home_keys();
                    (ui.texts.t(title), line.map(|k| ui.texts.t(k)))
                } else {
                    // "All good" says it all; what needs a look says what.
                    let sub = view.banner.sub.text(&ui.texts);
                    (view.banner.title.text(&ui.texts), warn.then_some(sub))
                };
                let t = model::home::Tiles::from_state(&w);
                // Keyed on "files not encrypted", not on "no password" (UX
                // gate 0.2.89 pass 6).

                let place = alp_screen::status_view::Placement::from_state(&w);
                let elsewhere: Vec<&str> = alp_screen::status_view::ITEMS
                    .into_iter()
                    .filter(|i| place.in_window(i))
                    .collect();
                ui.tiles.show(&view, t.show, &elsewhere);
                let line = line.unwrap_or_default();
                ui.status.show_state(&w, &view, (&title, &line), warn);
                ui.status
                    .show_msgs(&ui.errs.borrow().shown(), dialogs::now());
                let url = model::gallery::url(&w);
                // Photos is always there; without a gallery yet it opens a
                // page that says why and opens the gallery once it is ready.
                let why = match model::gallery::why_not(&w) {
                    model::gallery::Why::Key(k) => ui.texts.t(k),
                    model::gallery::Why::Words(s) => s,
                };
                *ui.gallery_why.borrow_mut() = why.clone();
                let stuck = w["immich"]["stuck"].as_bool() == Some(true);
                ui.gallery_stuck.set(stuck);
                let on_photos = ui.stack.visible_child_name().as_deref() == Some("gallery");
                let had = ui.gallery_url.borrow().clone();
                match (&url, on_photos) {
                    (None, true) => ui.gallery.show_waiting(&why, stuck),
                    (Some(u), true) if had.as_ref() != Some(u) => {
                        let c = ui.client.clone();
                        ui.gallery.open(u, &c);
                    }
                    (Some(u), false) if !ui.in_setup.get() => {
                        ui.gallery.load_early(u, &ui.client);
                    }
                    (None, false) => ui.gallery.close(),
                    _ => {}
                }
                let ready = url.is_some();
                *ui.gallery_url.borrow_mut() = url;
                let awaited = ui.gallery_awaited.replace(
                    !ready && view.gallery_state != alp_screen::home_view::GalleryState::NoDisk,
                );
                let page = ui.stack.visible_child_name();
                match model::gallery::arrived(ready && awaited, page.as_deref(), ui.in_setup.get())
                {
                    Some(model::gallery::Arrived::Open) => ui.home.photos_btn.emit_clicked(),
                    Some(model::gallery::Arrived::Tell) => {
                        let words = ui.texts.t("home3.gallery.arrived");
                        let m = alp_screen::set::Msg::new("", alp_screen::set::Lv::Info, &words);
                        ui.errs.borrow_mut().add(m, dialogs::now());
                        ui.msgs.changed();
                        ui.status
                            .show_msgs(&ui.errs.borrow().shown(), dialogs::now());
                    }
                    None => {}
                }
                ui.pair.show_pending(&model::pairing::pending(&w));
                ui.set.about.update(&w);
                ui.fileman.update(&w);
                ui.set.time.update(&w);
                ui.set.power.update(&w);
                ui.reminders.show(&w);
                ui.search.show(&w);
                ui.status.sync_asks();
                ui.set.phones.update(&w);
                ui.set.account.update(&w);
                ui.set.disk.update(&w);
                ui.set.chain.update(&w);
                ui.set.display.update(&w, ui.local.get());
                ui.set.mouse.update(&w);
                show_net(&ui.set, &ui.texts, &w);
                ui.set.net_ip.update(&w);
                let (can_install, job) = model::install::state(&w);
                ui.set.can_install.set(can_install);
                // The image keeps the installer: offered only from the stick.
                ui.set
                    .advanced
                    .set_visible(can_install && ui.where_.on_stick());
                ui.set.adv.update(&w);
                ui.inst.show_job(&job);
                // Setup over: also the setup's Where page ("Set up later"
                // after the password, laptop report 0.2.93).
                if alp_screen::bootpage::setup_over_covers(
                    ui.stack.visible_child_name().as_deref(),
                    ui.where_.opened_from_settings(),
                ) {
                    ui.saver.stop();
                    ui.stack.set_visible_child_name("home");
                }
            } else {
                // The 0.3 lock screen (demo 0.28): "All good" or "Needs a
                // look", then Disks and Phones.
                let view = alp_screen::lock_view::lock_view(&w, dialogs::now());
                ui.lock.status.set_label(&view.status.title.text(&ui.texts));
                let t = model::home::Tiles::from_state(&w);
                ui.lock.tiles.show(&ui.texts, &view, t.archive_locked);
                ui.lock.activity.set_visible(ui.local.get().activity);
                let sign = model::attention_icon(&w);
                let (icon, tone) = if sign == model::HEAT_ICON {
                    (sign, Tone::Warn)
                } else if s.level.needs_user() {
                    level_look(s.level)
                } else if view.status.attention {
                    ("dialog-warning-symbolic", Tone::Warn)
                } else {
                    ("object-select-symbolic", Tone::Ok)
                };
                style::set_icon(&ui.lock.badge, icon);
                tone.apply(&ui.lock.badge);
                ui.gallery.close();
                ui.msgs.close();
                ui.pair.locked();
                // Words still on a page are wiped, however they got there.
                ui.set.chain.wipe_seed();
                ui.setup.wipe_words();
                if !matches!(
                    ui.stack.visible_child_name().as_deref(),
                    Some("lock" | "saver")
                ) {
                    ui.stack.set_visible_child_name("lock");
                    ui.lock.password.grab_focus();
                }
            }
            redraw_bar(ui);
        }
        Msg::State(Err(e)) => {
            let line = if e.key == "api.unreachable" {
                ui.texts.t("app.starting")
            } else {
                ui.texts.err(&e.key, &e.message)
            };
            // Not answering: never the green check, a waiting look.
            if !ui.seen_state.get() {
                // Nothing known yet: the neutral page stays; it says why.
                ui.wait_label.set_label(&line);
            }
            ui.lock
                .badge
                .set_icon_name(Some("content-loading-symbolic"));
            Tone::Warn.apply(&ui.lock.badge);
            ui.lock.status.set_label(&line);
        }
        Msg::Install(m) => ui.inst.handle(m),
        Msg::Pair(m) => ui.pair.handle(m),
        Msg::Setup(m) => ui.setup.handle(m),
        Msg::Start(m) => ui.start.handle(m),
        Msg::Where(m) => ui.where_.handle(m),
        Msg::ErrorsChanged => {
            ui.bar.set_kind_dot(ui.errs.borrow().kind_dot());
            ui.status
                .show_msgs(&ui.errs.borrow().shown(), dialogs::now());
            draw_alerts(ui);
            ui.msgs.changed();
            ui.log.changed();
            ui.set.notes.changed();
        }
        Msg::OpenLog => {
            ui.msgs.close();
            ui.log.open(&ui.stack);
        }
        Msg::OpenSysLog => {
            ui.msgs.close();
            ui.syslog.open();
        }
        Msg::OpenFileManager => {
            ui.msgs.close();
            ui.fileman.show();
        }
        Msg::Refresh => {
            let (c, tx) = (ui.client.clone(), ui.tx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(Msg::Read(c.state()));
            });
        }
        Msg::SignedIn(r) => {
            ui.lock.sign_in.set_sensitive(true);
            match r {
                Ok(_) => {
                    ui.lock.error.set("");
                    // A running format is shown again.
                    let page = if ui.set.adv.formatting() {
                        "format"
                    } else {
                        "home"
                    };
                    ui.stack.set_visible_child_name(page);
                }
                Err(e) => {
                    let text = if e.retry_after > 0 {
                        ui.texts
                            .fill("unlock.wait", &[("n", &e.retry_after.to_string())])
                    } else {
                        ui.texts.err(&e.key, &e.message)
                    };
                    ui.lock.error.set(&text);
                    ui.lock.password.grab_focus();
                }
            }
        }
    }
}

/// The reset page over every other page, the lock page too: it holds no
/// secret, and a person who does not see it could switch the computer off.
fn show_reset(ui: &Ui, w: &serde_json::Value) {
    ui.seen_state.set(true);
    let Some(s) = alp_screen::set::reset_show(w, ui.open.get(), ui.set.adv.has_reset_page()) else {
        return;
    };
    if s.lock {
        lock_down(ui);
    }
    if s.build {
        ui.set
            .adv
            .reset_progress(w["archive"]["job"]["message"].as_str());
    }
    ui.set.adv.update(w);
    if ui.saver.running() {
        ui.saver.stop();
    }
    ui.stack.set_visible_child_name("reset");
    redraw_bar(ui);
}

/// The signed-in screen locks (alpd says so, the photo frame, the lock
/// button): nothing of that session stays, at once.
fn lock_down(ui: &Ui) {
    // Also for answers still on their way (`Ctx::show_page`).
    ui.open.set(false);
    if let Some(win) = window(ui) {
        lockdown::forget_session(&win);
    }
    lockdown::forget_pages(&ui.stack);
    ui.set.adv.close_windows();
}

fn window(ui: &Ui) -> Option<adw::ApplicationWindow> {
    ui.stack.root().and_downcast()
}

/// The icon and colour for an overall level (never colour alone).
fn level_look(level: model::Level) -> (&'static str, Tone) {
    match model::bar::Tone::of(level) {
        model::bar::Tone::Ok => ("object-select-symbolic", Tone::Ok),
        model::bar::Tone::Warn => ("dialog-warning-symbolic", Tone::Warn),
        model::bar::Tone::Bad => ("dialog-error-symbolic", Tone::Bad),
    }
}

/// A settings row with a coloured icon in front.
fn icon_row(title: &str, icon: &str, tone: Tone) -> adw::ActionRow {
    let r = adw::ActionRow::builder().title(title).build();
    r.add_prefix(&style::chip(icon, tone, 20));
    r
}

/// The row of the tab Settings opens on (`settings_tabs::FIRST`).
fn first_tab(l: &gtk4::ListBox) -> Option<gtk4::ListBoxRow> {
    (0..)
        .map_while(|i| l.row_at_index(i))
        .find(|r| r.widget_name() == alp_screen::settings_tabs::FIRST)
}

/// The settings page: About, date and time, updates, phones, power. The
/// way back is the top bar's Home button.
fn settings_page(ctx: &dialogs::Ctx, setup: &Rc<setup::SetupUi>) -> (gtk4::Box, SettingsUi) {
    let texts = &*ctx.texts;
    // Categories as in the 0.2.6 console: a list on the left, one page on
    // the right (each a libadwaita settings page that scrolls).
    let page = |_: ()| {
        let p = adw::PreferencesPage::new();
        p.set_vexpand(true);
        p
    };

    // Phones.
    let phones = phones::PhonesUi::new(ctx);
    let phones_page = phones.page.clone();
    let account = account::AccountUi::new(ctx, setup.clone());
    let password_page = account.page.clone();
    let disk = disk::DiskUi::new(ctx, account.clone());
    let disk_page = disk.page.clone();
    let display = display::DisplayUi::new(ctx);
    let display_page = display.page.clone();
    let mouse = display::mouse::MouseUi::new(ctx);
    let mouse_page = mouse.page.clone();
    let chain = chain::ChainUi::new(ctx);
    let chain_page = chain.page.clone();

    // Time & Language, Power and About (pages.rs).
    let time = pages::TimeUi::new(ctx);
    let time_page = time.page.clone();
    let power = pages::PowerUi::new(ctx);
    let power_page = power.page.clone();
    let about = pages::AboutUi::new(ctx);
    let about_page = about.page.clone();

    // Network: how the computer is connected, and Wi-Fi.
    let network_page = page(());
    let net_group = adw::PreferencesGroup::new();
    let network = pages::row(
        &texts.t("status.network"),
        "",
        "network-wireless-symbolic",
        Tone::Blue,
    );
    let network_btn = style::button("go-next-symbolic", &texts.t("set.change"), &[]);
    network_btn.set_valign(gtk4::Align::Center);
    network.add_suffix(&network_btn);
    net_group.add(&network);
    // What people look for here (UX review 0.2.86, P1 daily 3): the
    // address phones use, and the Wi-Fi name when a cable is the main way.
    let net_address = pages::row(
        &crate::setup::text(texts, "set.net.address", "Address phones use"),
        "",
        "phone-symbolic",
        Tone::Violet,
    );
    net_address.set_subtitle_selectable(true);
    net_address.set_visible(false);
    net_group.add(&net_address);
    let net_wifi = pages::row(
        &texts.t("hw.net.v.wifi"),
        "",
        "network-wireless-symbolic",
        Tone::Blue,
    );
    net_wifi.set_visible(false);
    net_group.add(&net_wifi);
    network_page.add(&net_group);
    // Automatic or a fixed address (ADR 0045); a waiting change on top.
    let net_ip = network::NetworkUi::new(ctx);
    network_page.add(&net_ip.wait_group);
    network_page.add(&net_ip.speed_group);
    network_page.add(&net_ip.group);

    // Advanced: install on this computer (only while running from a stick).
    let adv = advanced::AdvancedUi::new(ctx);
    let advanced_page = adv.page.clone();
    {
        let a = adv.clone();
        disk.disks_btn.connect_clicked(move |b| a.open_disks(b));
    }
    let install_btn = style::button("go-next-symbolic", &texts.t("set.install.go"), &[]);
    install_btn.set_valign(gtk4::Align::Center);
    let install_row = icon_row(
        &texts.t("install.open"),
        "drive-harddisk-symbolic",
        Tone::Teal,
    );
    install_row.set_subtitle(&texts.t("set.install.d"));
    install_row.add_suffix(&install_btn);
    let advanced = adw::PreferencesGroup::builder().visible(false).build();
    advanced.add(&install_row);
    advanced_page.add(&advanced);

    // The category list and the pages.
    let pages = gtk4::Stack::builder()
        .transition_type(gtk4::StackTransitionType::Crossfade)
        .hexpand(true)
        .build();
    let list = gtk4::ListBox::builder()
        .css_classes(["cat-list"])
        .selection_mode(gtk4::SelectionMode::Single)
        .build();
    list.update_property(&[gtk4::accessible::Property::Label(&texts.t("home.settings"))]);
    // The tab demo 0.28 added that has no page of its own yet
    // (`settings_tabs::Tab::page_today`): All disks opens Advanced > Disks
    // (behind the password).
    // Notifications and logs (0.3 S17): the list itself, drawn from
    // `notes_view`; the activity log window is one button on it.
    let notes_page = page(());
    let notes = notes_page::NotesPage::new(ctx);
    {
        let g = adw::PreferencesGroup::new();
        g.add(&notes.root);
        notes_page.add(&g);
    }
    let all_disks_page = page(());
    {
        let row = icon_row(
            &texts.t("disk.actions"),
            "drive-multidisk-symbolic",
            Tone::Ok,
        );
        row.set_subtitle(&crate::setup::text(
            texts,
            "disk.actions.d",
            "Check the disk's health, or make it safe to unplug.",
        ));
        let b = style::button(
            "go-next-symbolic",
            &crate::setup::text(texts, "disk.actions.go", "Open"),
            &[],
        );
        b.set_valign(gtk4::Align::Center);
        let a = adv.clone();
        b.connect_clicked(move |b| a.open_disks(b));
        row.add_suffix(&b);
        row.set_activatable_widget(Some(&b));
        // Every disk connected (demo 0.28), then its own page.
        let every = adw::PreferencesGroup::new();
        every.add(&disks::all::AllDisks::new(ctx).root);
        all_disks_page.add(&every);
        let g = adw::PreferencesGroup::new();
        g.add(&row);
        all_disks_page.add(&g);
    }
    // Volume, output and a test sound (ADR 0059).
    let sound_page = page(());
    sound_page.add(&display::sound::ui(ctx).group);
    let page_of = |id: &str| -> Option<&adw::PreferencesPage> {
        Some(match id {
            "display" => &display_page,
            "time" => &time_page,
            "network" => &network_page,
            "sound" => &sound_page,
            "power" => &power_page,
            "mouse" => &mouse_page,
            "about" => &about_page,
            "phones" => &phones_page,
            "gallery" => &adv.gallery,
            "password" => &password_page,
            "notes" => &notes_page,
            "disk" => &disk_page,
            "disks" => &all_disks_page,
            "advanced" => &advanced_page,
            _ => return None,
        })
    };
    // Family Chain stays out of Settings until the feature is ready (owner
    // 2026-12-12): its page is kept, with no row.
    style::rows_may_wrap(chain_page.upcast_ref());
    pages.add_named(&chain_page, Some("chain"));
    // The tabs in four groups (S15), a heading row per group.
    let mut cat_rows: Vec<(String, gtk4::ListBoxRow)> = Vec::new();
    for group in alp_screen::settings_tabs::groups() {
        let head = gtk4::Label::builder()
            .label(texts.t(group.label_key))
            .xalign(0.0)
            .build();
        let head_row = gtk4::ListBoxRow::builder()
            .child(&head)
            .activatable(false)
            .selectable(false)
            .css_classes(["cat-head"])
            .build();
        list.append(&head_row);
        for tab in group.tabs {
            let Some(p) = page_of(tab.id) else { continue };
            let name = texts.t(tab.label_key);
            style::rows_may_wrap(p.upcast_ref());
            pages.add_named(p, Some(tab.id));
            let line = gtk4::Box::builder().spacing(style::px(10)).build();
            line.append(&pages::shell::tab_icon(tab.id));
            line.append(&gtk4::Label::builder().label(&name).xalign(0.0).build());
            let row = gtk4::ListBoxRow::builder()
                .child(&line)
                .name(tab.id)
                .build();
            row.update_property(&[gtk4::accessible::Property::Label(&name)]);
            list.append(&row);
            cat_rows.push((tab.id.to_string(), row.clone()));
            style::page_name(p, &pages::shell::heading(texts, tab.id, &name));
        }
    }
    {
        let pages = pages.clone();
        // Advanced asks for the password (once per 10 minutes); until it
        // is given, the list stays where it was.
        let shown = Rc::new(RefCell::new(String::from(alp_screen::settings_tabs::FIRST)));
        let adv = adv.clone();
        let note = ctx.note.clone();
        list.connect_row_selected(move |l, row| {
            let Some(row) = row else { return };
            let key = row.widget_name().to_string();
            let locked = alp_screen::settings_tabs::find(&key).is_some_and(|t| t.needs_password);
            if locked && !adv.is_open() {
                let back = first_tab(l);
                let prev = shown.borrow().clone();
                let prev_row = (0..)
                    .map_while(|i| l.row_at_index(i))
                    .find(|r| r.widget_name() == prev.as_str())
                    .or(back);
                l.select_row(prev_row.as_ref());
                let (l2, row2) = (l.clone(), row.clone());
                adv.ask(l, move || l2.select_row(Some(&row2)));
                return;
            }
            if locked {
                adv.extend();
            }
            // A message belongs to the page it came from (QA 0.3.0 #3:
            // "Not found." stayed on every page after one failed switch).
            if *shown.borrow() != key {
                note.set("");
            }
            *shown.borrow_mut() = key.clone();
            pages.set_visible_child_name(&key);
        });
    }
    {
        // Coming back to Settings after the password ran out: not on Advanced.
        let (adv, list) = (adv.clone(), list.clone());
        let note = ctx.note.clone();
        ctx.stack.connect_visible_child_notify(move |s| {
            if s.visible_child_name().as_deref() != Some("settings") {
                note.set("");
            }
            if s.visible_child_name().as_deref() == Some("settings")
                && !adv.is_open()
                && list.selected_row().is_some_and(|r| {
                    alp_screen::settings_tabs::find(&r.widget_name())
                        .is_some_and(|t| t.needs_password)
                })
            {
                list.select_row(first_tab(&list).as_ref());
            }
        });
    }
    list.select_row(first_tab(&list).as_ref());
    {
        let list = list.clone();
        *ctx.open_settings.borrow_mut() = Some(Box::new(move |cat| {
            // Old page names ("recovery", "msglog") open their new tab.
            let cat = alp_screen::settings_tabs::open(cat).id;
            if let Some((_, r)) = cat_rows.iter().find(|(k, _)| k == cat)
                && r.is_visible()
            {
                list.select_row(Some(r));
            }
        }));
    }
    let side = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .child(&list)
        .css_classes(["cat-side"])
        .build();

    let note = ctx.note.clone();
    let home = ctx.stack.clone();
    let b = pages::shell::frame(
        texts,
        &side,
        &style::with_messages(&pages, &[note.root.upcast_ref()]),
        move || home.set_visible_child_name("home"),
    );
    let ui = SettingsUi {
        notes,
        about,
        time,
        power,
        phones,
        account,
        disk,
        display,
        mouse,
        chain,
        can_install: Cell::new(false),
        note,
        advanced,
        adv,
        install_btn,
        network_btn,
        network,
        net_address,
        net_wifi,
        net_ip,
    };
    (b, ui)
}

/// Settings > Network: how the computer is connected.
fn show_net(ui: &SettingsUi, t: &Texts, w: &Value) {
    use alp_screen::start::{self, Net};
    let line = match start::net(w) {
        Net::Cable => t.t("net.connected.cable"),
        Net::Wifi(name) => t.fill("net.connected", &[("name", &name)]),
        Net::Waiting => t.t("net.waiting_address"),
        Net::None { .. } => t.t("hw.net.none"),
    };
    ui.network.set_subtitle(&line);
    let addr = start::phone_address(w).filter(|_| !matches!(start::net(w), Net::None { .. }));
    ui.net_address
        .set_subtitle(addr.as_deref().unwrap_or_default());
    ui.net_address.set_visible(addr.is_some());
    // The Wi-Fi name is in the line above when Wi-Fi is the way in.
    let wifi = start::wifi_name(w).filter(|_| matches!(start::net(w), Net::Cable));
    ui.net_wifi
        .set_subtitle(wifi.as_deref().unwrap_or_default());
    ui.net_wifi.set_visible(wifi.is_some());
}

/// One lock screen tile: a name, a value, a note, a coloured border.
struct Tile {
    frame: gtk4::Box,
    value: gtk4::Label,
    note: gtk4::Label,
    tone: Tone,
}

/// The border of a lock screen tile while all is well.
fn tile_edge(tone: Tone) -> &'static str {
    if tone == Tone::Ok {
        "edge-ok"
    } else {
        "edge-phones"
    }
}

impl Tile {
    fn new(key: &str, tone: Tone) -> Self {
        let frame = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .css_classes(["glass"])
            .build();
        let inner = gtk4::Box::builder()
            .margin_top(style::px(14))
            .margin_bottom(style::px(14))
            .margin_start(style::px(16))
            .margin_end(style::px(16))
            .valign(gtk4::Align::Center)
            .vexpand(true)
            .build();
        let value = style::text("", &["tile-value"], false);
        let note = style::text("", &["dim-label", "caption"], false);
        // At most two lines under the name (UX gate 0.2.87): the value and
        // one short note, each on one line, cut with "…" (the full text is
        // in the tooltip and the spoken label).
        for l in [&value, &note] {
            l.set_wrap(false);
            l.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            l.set_single_line_mode(true);
        }
        let words = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(4))
            .hexpand(true)
            .build();
        let name = style::text(key, &["title-3"], false);
        name.set_wrap(false);
        name.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        words.append(&name);
        words.append(&value);
        words.append(&note);
        inner.append(&words);
        frame.append(&inner);
        // Demo 0.28 (lock screen): no icon, the name first, the border in
        // the tile's colour.
        frame.add_css_class(tile_edge(tone));
        Tile {
            frame,
            value,
            note,
            tone,
        }
    }

    /// `alarm`: the value needs a look (amber, with a warning icon).
    fn set(&self, value: &str, note: &str, alarm: bool) {
        self.value.set_label(value);
        self.note.set_label(note);
        let tip = if note.is_empty() {
            value.to_string()
        } else {
            format!("{value}\n{note}")
        };
        self.frame.set_tooltip_text(Some(&tip));
        self.note.set_visible(!note.is_empty());
        // The border says it too (QA U08).
        if alarm {
            self.frame.remove_css_class(tile_edge(self.tone));
            self.frame.add_css_class("edge-warn");
        } else {
            self.frame.remove_css_class("edge-warn");
            self.frame.add_css_class(tile_edge(self.tone));
        }
        if alarm {
            self.value.add_css_class("warning");
        } else {
            self.value.remove_css_class("warning");
        }
    }
}

/// The home page, right on the wallpaper: the tiles and nothing else. Every
/// message stands in the status window, or in the bottom bar when it cannot
/// wait: anything here would move the tiles (owner 2026-12-25, ADR 0082).
/// With what scrolls in it, so that room can be kept free at its sides.
/// The owner's rule (ADR 0083), run by the display test in `lockdown.rs`:
/// messages, warnings and "too hot" come, and no tile moves.
#[cfg(test)]
fn no_message_moves_the_tiles(ctx: &dialogs::Ctx, win: &adw::ApplicationWindow, wait: &dyn Fn()) {
    use alp_screen::set::{Lv, Msg};
    let tiles = home3::Home3::new(&ctx.texts);
    let (scroll, room) = home_layout(&tiles);
    let over = gtk4::Overlay::builder()
        .child(&scroll)
        .vexpand(true)
        .build();
    let status = status_window::StatusWin::new(&ctx.texts, &over, &room);
    let alert = lockalert::LockAlert::new(ctx);
    status.add_ask(alert.widget());
    let heat = heat_note(&ctx.texts);
    let stick = BarNote::stick(&ctx.texts, &std::rc::Rc::default());
    let lock = gtk4::Button::with_label("Lock");
    let foot = note_bar(&heat, &stick, Some(lock.upcast_ref()));
    let home = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    home.append(&over);
    home.append(&foot);
    // A page with a message of its own, as Files and Settings have it.
    let note = style::Note::new("bad", "");
    let own = gtk4::Label::new(Some("tile"));
    let page = style::with_messages(&own, &[note.root.upcast_ref()]);
    let both = gtk4::Stack::new();
    both.add_named(&home, Some("home"));
    both.add_named(&page, Some("page"));
    win.set_default_size(1366, 768);
    win.set_content(Some(&both));
    let at = |w: &gtk4::Widget| w.compute_bounds(&both).map(|r| (r.x(), r.y(), r.width()));
    wait();
    let before = (at(tiles.tiles.upcast_ref()), at(foot.upcast_ref()));
    assert!(before.0.is_some_and(|b| b.2 > 100.0), "{before:?}");
    let long = "A message with many words that needs more than one line. ".repeat(4);
    let list = [Msg::new("sv:1", Lv::Bad, &long)];
    alert.update(&list, true);
    status.show_msgs(&list, 0);
    status.sync_asks();
    heat.set_visible(true);
    stick.show(true, false);
    wait();
    let after = (at(tiles.tiles.upcast_ref()), at(foot.upcast_ref()));
    assert_eq!(before, after, "a message moved the tiles or the bottom bar");
    // The start stick's message: in the middle, and gone once it is closed.
    heat.set_visible(false);
    wait();
    let (x, _, wide) = at(stick.root.upcast_ref()).expect("the message is there");
    let (from, _, all) = at(foot.upcast_ref()).expect("the bar is there");
    let off = (x + wide / 2.0) - (from + all / 2.0);
    assert!(off.abs() < 20.0, "{off} off the middle of the bar");
    stick.show(false, false);
    assert!(!stick.root.is_visible());
    stick.show(true, false);
    let close = stick.root.last_child().and_downcast::<gtk4::Button>();
    close.expect("a button to close it").emit_clicked();
    assert!(!stick.root.is_visible());
    stick.show(true, false);
    assert!(!stick.root.is_visible(), "closed, and it came back");
    wait();
    let after = (at(tiles.tiles.upcast_ref()), at(foot.upcast_ref()));
    assert_eq!(before, after, "closing the message moved something");
    // The unplugged disk: closed until it was back and went away again.
    let away = BarNote::disk(&ctx.texts);
    away.show(true, true);
    assert!(away.root.get_visible());
    let close = away.root.last_child().and_downcast::<gtk4::Button>();
    close.expect("a button to close it").emit_clicked();
    away.show(true, true);
    assert!(!away.root.get_visible(), "closed, and it came back");
    away.show(false, true);
    away.show(true, true);
    assert!(away.root.get_visible(), "unplugged again, and not told");
    waits_stay_in_the_middle(&both, wait);
    both.set_visible_child_name("page");
    wait();
    let before = at(own.upcast_ref());
    note.set(&long);
    wait();
    assert!(note.root.is_mapped());
    assert_eq!(before, at(own.upcast_ref()), "a message moved the page");
}

/// What waits stands in the middle, and a page that grows past the window
/// (its scroll bar comes) does not push it aside (the owner, 2026-12-26).
#[cfg(test)]
fn waits_stay_in_the_middle(both: &gtk4::Stack, wait: &dyn Fn()) {
    // The bar's place is said in the style sheet.
    style::install(&style::Theme::DEFAULT);
    both.root().inspect(|r| r.add_css_class("alp"));
    let at = |w: &gtk4::Widget| w.compute_bounds(both).map(|r| (r.x(), r.y(), r.width()));
    let title = style::text("One moment, please", &["title-1"], true);
    let note = style::Note::new("", "");
    let list = gtk4::Box::builder()
        .height_request(3000)
        .visible(false)
        .build();
    let steps = setup::milestones::Milestones::new(&["Opening".into(), "A longer step".into()]);
    let page = style::scroll(&style::panel(
        &[
            title.upcast_ref(),
            note.root.upcast_ref(),
            steps.root.upcast_ref(),
            list.upcast_ref(),
        ],
        8000,
    ));
    both.add_named(&page, Some("waits"));
    both.set_visible_child_name("waits");
    note.wait("Looking for networks...");
    wait();
    let middle = |w: &gtk4::Widget| at(w).map_or(0.0, |(x, _, wide)| x + wide / 2.0);
    let icon = note.root.first_child();
    let (icon, words) = (icon.expect("an icon"), &note.label);
    let (from, (x, _, wide)) = (
        at(&icon).expect("there").0,
        at(words.upcast_ref()).expect("there"),
    );
    let half = middle(both.upcast_ref());
    assert!(((from + x + wide) / 2.0 - half).abs() < 4.0, "a wait aside");
    let list_of = steps.root.first_child().expect("the steps");
    let all = [title.upcast_ref::<gtk4::Widget>(), &list_of];
    let before = all.map(middle);
    assert!(before.iter().all(|m| (m - half).abs() < 2.0), "{before:?}");
    steps.at(Some(1));
    list.set_visible(true);
    wait();
    assert_eq!(before, all.map(middle), "the scroll bar pushed the middle");
    note.set("said");
    wait();
    assert!(at(&icon).expect("there").0 < 100.0, "a message is no wait");
}

fn home_layout(tiles: &home3::Home3) -> (gtk4::ScrolledWindow, adw::Clamp) {
    let page = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(12))
        .margin_top(style::px(18))
        .margin_bottom(style::px(18))
        .margin_start(style::px(20))
        .margin_end(style::px(20))
        .build();
    page.append(&tiles.tiles);
    page.append(&tiles.info);
    // sp: follows the screen scale by itself (see the lock page).
    let room = adw::Clamp::builder()
        .maximum_size(1000)
        .tightening_threshold(1000)
        .child(&page)
        .build();
    (style::scroll(&room), room)
}
