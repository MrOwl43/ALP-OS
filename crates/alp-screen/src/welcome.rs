// SPDX-License-Identifier: AGPL-3.0-or-later
//! The first setup pages before the install choice, in the setup v3 order
//! (ADR 0034): Welcome (the hardware check, the language, the screen, the
//! network line), Network (cable or Wi-Fi), then the time zone on its own
//! page. The Network and time-zone pages are also opened from Settings.

mod phone_net;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::time::Instant;

use alp_screen::api::{ApiError, Client};
use alp_screen::i18n::Texts;
use alp_screen::start::{self, Net, WifiNet, driver_missing};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::Msg;
use crate::setup::{page_at, text};
use crate::style::{self, Tone};

pub const WELCOME: &str = "start-welcome";
pub const NETWORK: &str = "start-network";
pub const ZONE: &str = "start-zone";
const ZONE_TAB: &str = "/usr/share/zoneinfo/zone1970.tab";
const COUNTRIES: &str = "/usr/share/zoneinfo/iso3166.tab";

pub enum StartMsg {
    Networks(Result<Value, ApiError>),
    Joined(Result<Value, ApiError>),
    ZoneSaved(Result<Value, ApiError>),
    /// The answer to "Install" on a Wi-Fi driver (ADR 0042).
    Driver(Result<Value, ApiError>),
}

/// The early setup page still to show (Welcome, Network, the time zone),
/// or none once all three are done. Only these answers decide it: the zone
/// page showing does not hold the setup there once confirmed (CI
/// 2026-12-05, T-SCREEN-01: Continue on the time zone stayed on it).
fn early_page(welcomed: bool, net_done: bool, zone_done: bool) -> Option<&'static str> {
    if !welcomed {
        Some(WELCOME)
    } else if !net_done {
        Some(NETWORK)
    } else if !zone_done {
        Some(ZONE)
    } else {
        None
    }
}

/// A join alpd says nothing about is given up after so long.
const JOIN_UNKNOWN_SECS: u64 = 30;

/// The time in `zone` (UTC when none or unknown) at `secs`.
#[allow(deprecated)] // TimeZone::new: the build machines' GLib is older than 2.68.
fn tz(zone: Option<&str>) -> glib::TimeZone {
    zone.map_or_else(glib::TimeZone::utc, |z| glib::TimeZone::new(Some(z)))
}

thread_local! {
    /// The time zone the owner chose (from the state), for every clock and
    /// date the screen shows. The computer's own zone is usually UTC.
    static CHOSEN_ZONE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn set_zone(z: Option<&str>) {
    CHOSEN_ZONE.with(|c| *c.borrow_mut() = z.map(str::to_string));
}

/// The chosen zone in words: "Japan, Tokyo".
pub(crate) fn zone_label() -> String {
    let z = CHOSEN_ZONE.with(|c| c.borrow().clone());
    // The tables are part of the image: read once.
    static PLACES: std::sync::OnceLock<std::collections::HashMap<String, String>> =
        std::sync::OnceLock::new();
    z.as_ref()
        .and_then(|z| {
            PLACES
                .get_or_init(|| {
                    start::places(
                        &std::fs::read_to_string(ZONE_TAB).unwrap_or_default(),
                        &std::fs::read_to_string(COUNTRIES).unwrap_or_default(),
                    )
                })
                .get(z)
                .cloned()
        })
        .unwrap_or_else(|| start::zone_city(z.as_deref()))
}

/// `d` in the chosen zone.
pub(crate) fn in_zone(d: &glib::DateTime) -> Result<glib::DateTime, glib::BoolError> {
    let z = CHOSEN_ZONE.with(|c| c.borrow().clone());
    d.to_timezone(&tz(z.as_deref()))
}

/// Now, in the chosen zone.
pub(crate) fn now() -> Result<glib::DateTime, glib::BoolError> {
    in_zone(&glib::DateTime::now_utc()?)
}

pub(crate) fn at(secs: i64, zone: Option<&str>) -> Option<glib::DateTime> {
    glib::DateTime::from_unix_utc(secs)
        .ok()?
        .to_timezone(&tz(zone))
        .ok()
}

pub fn wall(secs: i64, zone: Option<&str>) -> String {
    at(secs, zone)
        .and_then(|d| d.format("%a %e %b, %H:%M").ok())
        .map(|s| s.replace("  ", " "))
        .unwrap_or_default()
}

/// Minutes east of UTC of `zone` at `secs`.
fn offset_min(zone: Option<&str>, secs: i64) -> i64 {
    at(secs, zone).map_or(0, |d| d.utc_offset().as_minutes())
}

/// "UTC+2", "UTC-3:30", "UTC".
fn offset_text(min: i64) -> String {
    if min == 0 {
        return "UTC".into();
    }
    let sign = if min < 0 { '-' } else { '+' };
    let (h, m) = (min.abs() / 60, min.abs() % 60);
    if m == 0 {
        format!("UTC{sign}{h}")
    } else {
        format!("UTC{sign}{h}:{m:02}")
    }
}

fn button(icon: &str, s: &str, main: bool) -> gtk4::Button {
    let b = style::button(
        icon,
        s,
        if main {
            &["suggested-action", "pill"][..]
        } else {
            &["pill"][..]
        },
    );
    b.set_valign(gtk4::Align::Center);
    b
}

fn row(title: &str, icon: &str, tone: Tone) -> adw::ActionRow {
    let r = adw::ActionRow::builder().title(title).build();
    r.add_prefix(&style::chip(icon, tone, 20));
    r
}

/// "Hardware rating N / 10" with a bar, its chip, the photo search level
/// (or the advice not to install) and a "?" (demo 0.28 `HWHELP`).
fn rating_row(t: &Texts, r: &start::Rating) -> adw::ActionRow {
    let tone = match r.score {
        1 => Tone::Bad,
        2..=3 => Tone::Warn,
        _ => Tone::Ok,
    };
    let icon = if r.not_recommended {
        "dialog-warning-symbolic"
    } else {
        "computer-symbolic"
    };
    let row = row(
        &t.fill("rating.title", &[("n", &r.score.to_string())]),
        icon,
        tone,
    );
    let sub = if r.not_recommended {
        t.t("rating.too_old")
    } else {
        t.fill("rating.search.line", &[("level", &t.t(&r.search))])
    };
    row.set_subtitle(&glib::markup_escape_text(&sub));
    row.set_subtitle_lines(0);
    let bar = gtk4::LevelBar::builder()
        .min_value(0.0)
        .max_value(10.0)
        .value(f64::from(r.score))
        .width_request(style::px(110))
        .valign(gtk4::Align::Center)
        .build();
    bar.set_accessible_role(gtk4::AccessibleRole::Presentation);
    row.add_suffix(&bar);
    let chip = gtk4::Label::builder()
        .label(t.t(&r.label))
        .css_classes([
            "pill-chip",
            match tone {
                Tone::Bad => "tone-bad",
                Tone::Warn => "tone-warn",
                _ => "tone-ok",
            },
        ])
        .valign(gtk4::Align::Center)
        .build();
    row.add_suffix(&chip);
    let help = style::Help::new(&t.t("rating.help"), &t.t("rating.help.title"));
    row.add_suffix(&help.button);
    row
}

fn group_of(rows: &[&gtk4::Widget]) -> gtk4::ListBox {
    let l = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    for r in rows {
        l.append(*r);
    }
    l
}

pub struct StartUi {
    texts: Rc<Texts>,
    client: Arc<Client>,
    tx: mpsc::Sender<Msg>,
    stack: gtk4::Stack,
    /// This start: Welcome pressed, Network left (with or without one).
    welcomed: Cell<bool>,
    net_done: Cell<bool>,
    /// The time zone step was confirmed (setup v3: its own page).
    zone_done: Cell<bool>,
    /// The zone is on its way to alpd: Confirm and Back wait for the answer.
    zone_saving: Cell<bool>,
    /// Welcome and Network were skipped once for a job already running.
    resumed: Cell<bool>,
    /// Where Network and Time zone go back to: the setup, or Settings.
    from_settings: Cell<bool>,
    last: RefCell<Value>,
    // Welcome.
    hw_list: gtk4::ListBox,
    /// The check rows, and whether each sits inside Details.
    hw_rows: RefCell<Vec<(adw::ActionRow, bool)>>,
    hw_key: RefCell<String>,
    /// "This computer is ready", with the checks inside (Details).
    ready: adw::ExpanderRow,
    ready_chip: gtk4::Image,
    rated: style::Pill,
    /// Resolution and scale on Welcome.
    screen: RefCell<Option<Rc<crate::display::ScreenRows>>>,
    screen_slot: gtk4::Box,
    facts: gtk4::ListBox,
    net_row: adw::ActionRow,
    /// "Ready" at the end of the Network row.
    net_ok: gtk4::Box,
    /// "No network cable?": a phone on a USB cable instead.
    no_cable: gtk4::Button,
    phone_net: RefCell<Option<Rc<phone_net::PhoneNetUi>>>,
    /// A known Wi-Fi chip without its driver, with Install (ADR 0042;
    /// diagram wifi-drivers, 1): shown once a network is there.
    driver_row: adw::ActionRow,
    driver_btn: gtk4::Button,
    driver_id: RefCell<String>,
    /// The install was asked for; alpd has not answered.
    driver_asked: Cell<bool>,
    driver_err: RefCell<Option<String>>,
    net_icon: gtk4::Image,
    small: style::Note,
    welcome_go: gtk4::Button,
    // Network.
    net_note: style::Note,
    wifi_box: gtk4::Box,
    wifi_list: gtk4::ListBox,
    wifi_rows: RefCell<Vec<adw::ActionRow>>,
    nets: RefCell<Vec<WifiNet>>,
    wifi_note: style::Note,
    looking: Cell<bool>,
    chosen: RefCell<Option<WifiNet>>,
    /// The small window over the list that asks the Wi-Fi password.
    dlg: RefCell<Option<Rc<WifiDlg>>>,
    /// The connect this screen asked for: network and when it was sent.
    /// Only the job started by it may move the page (UX 0.2.87: an old job
    /// hid the form and repeated old errors at every state read).
    attempt: RefCell<Option<(String, Instant)>>,
    /// A cable is in: "Use Wi-Fi instead" opens the list (UX P1-5).
    use_wifi: gtk4::Button,
    want_wifi: Cell<bool>,
    net_on: adw::ActionRow,
    net_on_list: gtk4::ListBox,
    /// "Continue without internet" and its "?".
    net_skip: gtk4::Button,
    net_skip_q: gtk4::Button,
    net_go: gtk4::Button,
    net_back: gtk4::Button,
    // Time zone.
    zones: Vec<String>,
    /// "Japan, Tokyo" by zone.
    places: HashMap<String, String>,
    zone_rows: RefCell<Vec<(String, gtk4::ListBoxRow, gtk4::Label)>>,
    zone_list: gtk4::ListBox,
    zone_search: gtk4::SearchEntry,
    zone_chosen: RefCell<Option<String>>,
    /// The card with the time and the place; pressed: the list is open.
    zone_card: gtk4::ToggleButton,
    zone_time: gtk4::Label,
    zone_off: gtk4::Label,
    zone_prev: gtk4::Label,
    zone_prev_d: gtk4::Label,
    base_box: gtk4::Box,
    base_local: gtk4::CheckButton,
    base_utc: gtk4::CheckButton,
    base_unsure: gtk4::CheckButton,
    zone_note: style::Note,
    zone_go: gtk4::Button,
    zone_cancel: gtk4::Button,
    zone_steps: gtk4::Box,
}

impl StartUi {
    pub fn new(
        texts: Rc<Texts>,
        client: Arc<Client>,
        tx: mpsc::Sender<Msg>,
        stack: &gtk4::Stack,
    ) -> Rc<Self> {
        let t = &texts;
        // Welcome (UX review 0.2.86, P1 setup 4): one line "This computer
        // is ready", the checks behind Details; a row of its own only for
        // what is wrong.
        let hw_list = group_of(&[]);
        let ready = adw::ExpanderRow::builder()
            .title(t.t("welcome.computer"))
            .subtitle(text(t, "welcome.details", "Details"))
            .build();
        let ready_chip = style::chip("alp:pc", Tone::Blue, 20);
        ready.add_prefix(&ready_chip);
        // "Excellent" at the end of the row (demo), once it is known.
        let rated = style::pill("alp:check", "", Tone::Ok);
        rated.root.set_visible(false);
        ready.add_suffix(&rated.root);
        // The language (spec block 7: a picker, English by default). Only
        // English ships in v1, so the row shows it without a choice.
        let lang_row = row(
            &text(t, "welcome.language", "Language"),
            "preferences-desktop-locale-symbolic",
            Tone::Blue,
        );
        // One language today: the box stands as in the demo and the line
        // under the title says that more will come.
        lang_row.set_subtitle(&text(t, "welcome.language.only", "More languages later"));
        lang_row.add_suffix(&style::select_look(&text(
            t,
            "welcome.language.english",
            "English",
        )));
        lang_row.set_activatable(false);
        // Resolution and scale, before anything else is read (owner,
        // 0.2.86 test: the screen sometimes opens too small). Shown on the
        // page itself (spec R24, UX gate 0.2.89 P1-5), filled by set_ctx.
        let screen_slot = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .build();
        let net_row = adw::ActionRow::builder()
            .title(t.t("hw.item.network"))
            .build();
        let net_icon = style::chip("network-wired-symbolic", Tone::Blue, 20);
        net_row.add_prefix(&net_icon);
        let net_ok = style::pill("alp:check", &t.t("welcome.net.ready"), Tone::Ok).root;
        net_row.add_suffix(&net_ok);
        let no_cable = button("phone-symbolic", &t.t("phonenet.open"), false);
        no_cable.set_valign(gtk4::Align::Center);
        no_cable.set_visible(false);
        net_row.add_suffix(&no_cable);
        let driver_row = adw::ActionRow::builder().visible(false).build();
        driver_row.add_prefix(&style::chip("network-wireless-symbolic", Tone::Blue, 20));
        let driver_btn = button(
            "folder-download-symbolic",
            &text(t, "drivers.install", "Install"),
            false,
        );
        driver_btn.set_valign(gtk4::Align::Center);
        driver_row.add_suffix(&driver_btn);
        let facts = group_of(&[
            ready.upcast_ref(),
            net_row.upcast_ref(),
            driver_row.upcast_ref(),
            lang_row.upcast_ref(),
        ]);
        let small = style::Note::new("bad", "");
        let welcome_go = button("go-next-symbolic", &t.t("common.continue"), true);
        welcome_go.set_halign(gtk4::Align::End);
        welcome_go.add_css_class("pin");
        stack.add_named(
            &page_at(
                t,
                1,
                // Large text on a small screen: no picture, so the rows
                // stay in view.
                (
                    if style::roomy() {
                        "computer-symbolic"
                    } else {
                        ""
                    },
                    Tone::Grey,
                ),
                &t.t("welcome.title"),
                &t.t("welcome.lead.demo"),
                &[
                    // First: when the computer is too small, nothing else
                    // matters (and it must not sit below the fold).
                    small.root.upcast_ref(),
                    hw_list.upcast_ref(),
                    facts.upcast_ref(),
                    screen_slot.upcast_ref(),
                    style::text(&t.t("welcome.footer.yet"), &["lead"], true).upcast_ref(),
                    welcome_go.upcast_ref(),
                ],
                840,
            ),
            Some(WELCOME),
        );
        if let Some(p) = stack.child_by_name(WELCOME) {
            p.add_css_class("pg-welcome");
        }

        // Network.
        let net_note = style::Note::new("", "");
        let wifi_list = group_of(&[]);
        let look = button("view-refresh-symbolic", &t.t("net.wifi.look"), false);
        look.set_halign(gtk4::Align::Start);
        let wifi_note = style::Note::new("", "");
        let use_wifi = button(
            "network-wireless-symbolic",
            &text(t, "net.wifi.instead", "Use Wi-Fi instead"),
            false,
        );
        use_wifi.set_halign(gtk4::Align::Start);
        use_wifi.set_visible(false);
        let wifi_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(10))
            .build();
        wifi_box.append(&style::text(&t.t("net.wifi.choose"), &["heading"], false));
        wifi_box.append(&wifi_list);
        wifi_box.append(&look);
        wifi_box.append(&wifi_note.root);
        let net_back = button("go-previous-symbolic", &t.t("common.back"), false);
        let net_go = button("go-next-symbolic", &t.t("common.continue"), true);
        let nav = gtk4::Box::builder()
            .spacing(style::px(12))
            .css_classes(["pin"])
            .build();
        nav.append(&net_back);
        nav.append(&gtk4::Box::builder().hexpand(true).build());
        // Without a network: say what that means, and go on with a button
        // of its own (demo 0.28).
        let net_skip = button("", &t.t("net.skip"), false);
        let net_skip_q = style::Help::new(&t.t("net.skip.d"), &t.t("net.skip")).button;
        nav.append(&net_skip_q);
        nav.append(&net_skip);
        nav.append(&net_go);
        // Connected: one row that says so.
        let net_on = row("", "network-wired-symbolic", Tone::Ok);
        net_on.add_suffix(&style::pill("alp:check", &t.t("net.online"), Tone::Ok).root);
        let net_on_list = group_of(&[net_on.upcast_ref()]);
        net_on_list.set_visible(false);
        stack.add_named(
            &page_at(
                t,
                2,
                ("network-wireless-symbolic", Tone::Ok),
                &t.t("net.title"),
                &t.t("net.sub"),
                &[
                    net_note.root.upcast_ref(),
                    net_on_list.upcast_ref(),
                    use_wifi.upcast_ref(),
                    wifi_box.upcast_ref(),
                    nav.upcast_ref(),
                ],
                // As wide as the screen (owner, 2026-12-24).
                8000,
            ),
            Some(NETWORK),
        );

        // Time zone.
        let tab = std::fs::read_to_string(ZONE_TAB).unwrap_or_default();
        let zones = start::zones(&tab);
        let places = start::places(
            &tab,
            &std::fs::read_to_string(COUNTRIES).unwrap_or_default(),
        );
        let zone_search = gtk4::SearchEntry::builder()
            .placeholder_text(t.t("zone.search"))
            .build();
        zone_search.update_property(&[gtk4::accessible::Property::Label(&t.t("zone.search"))]);
        let zone_list = gtk4::ListBox::builder()
            .selection_mode(gtk4::SelectionMode::Single)
            .css_classes(["zone-list"])
            .build();
        zone_list.update_property(&[gtk4::accessible::Property::Label(&t.t("set.zone"))]);
        let zone_none = style::text(&t.t("zone.none"), &["dim-label"], false);
        zone_list.set_placeholder(Some(&zone_none));
        let zone_scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .min_content_height(style::px(200))
            .max_content_height(style::px(260))
            .child(&zone_list)
            .build();
        // Demo 0.28: one card with the time, the place and its offset; a
        // click opens the search and the list under it.
        let zone_menu = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .css_classes(["zone-menu"])
            .visible(false)
            .build();
        zone_menu.append(&zone_search);
        zone_menu.append(&zone_scroll);
        let zone_time = style::text("", &["zone-time"], false);
        zone_time.set_wrap(false);
        let zone_prev = style::text("", &["row-title"], false);
        let zone_off = style::text("", &["zone-off"], false);
        zone_off.set_wrap(false);
        zone_off.set_valign(gtk4::Align::Center);
        let place = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(3))
            .hexpand(true)
            .valign(gtk4::Align::Center)
            .build();
        place.append(&style::text(&t.t("set.zone"), &["row-sub"], false));
        place.append(&zone_prev);
        let card = gtk4::Box::builder().spacing(style::px(18)).build();
        card.append(&zone_time);
        card.append(&gtk4::Separator::new(gtk4::Orientation::Vertical));
        card.append(&place);
        card.append(&zone_off);
        card.append(&style::icon("go-down-symbolic", 16));
        let zone_card = gtk4::ToggleButton::builder()
            .child(&card)
            .css_classes(["zone-card"])
            .build();
        zone_card.update_property(&[gtk4::accessible::Property::Label(&t.t("set.zone"))]);
        let zone_lang = group_of(&[{
            let r = row(
                &t.t("welcome.language"),
                "preferences-desktop-locale-symbolic",
                Tone::Blue,
            );
            r.set_subtitle(&t.t("welcome.language.only"));
            r.add_suffix(&style::select_look(&t.t("welcome.language.english")));
            r.set_activatable(false);
            r
        }
        .upcast_ref()]);
        let why = gtk4::Box::builder().spacing(style::px(8)).build();
        why.append(&style::text(&t.t("zone.why"), &[], false));
        why.append(&style::Help::new(&t.t("zone.why.d"), &t.t("zone.why")).button);
        let zone_prev_d = style::text("", &["dim-label"], false);
        let base_q = style::text(&t.t("zone.which"), &["heading"], false);
        let base_local = gtk4::CheckButton::new();
        let base_utc = gtk4::CheckButton::new();
        base_utc.set_group(Some(&base_local));
        let base_unsure = gtk4::CheckButton::with_label(&t.t("zone.neither"));
        base_unsure.set_group(Some(&base_local));
        let base_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(6))
            .visible(false)
            .build();
        base_box.append(&base_q);
        base_box.append(&base_local);
        base_box.append(&base_utc);
        base_box.append(&base_unsure);
        base_box.append(&style::text(&t.t("zone.neither.d"), &["dim-label"], false));
        let zone_note = style::Note::new("bad", "");
        let zone_cancel = button("go-previous-symbolic", &t.t("common.cancel"), false);
        let zone_go = button("go-next-symbolic", &t.t("zone.confirm"), true);
        let znav = gtk4::Box::builder().spacing(style::px(12)).build();
        znav.append(&zone_cancel);
        znav.append(&gtk4::Box::builder().hexpand(true).build());
        znav.append(&zone_go);
        let zone_hero = style::hero("preferences-desktop-locale-symbolic", Tone::Blue);
        zone_hero.add_css_class("plain");
        // "Step 3 of 9 · Time zone" in the setup, hidden from Settings.
        let zone_steps = style::steps(crate::setup::ZONE_STEP, 9, "");
        // Cancel and Confirm stay in view (a 720 px screen cut them off).
        let zone_page = style::panel_pinned(
            &[
                zone_steps.upcast_ref(),
                zone_hero.upcast_ref(),
                style::text(&t.t("zone.title"), &["title-1"], true).upcast_ref(),
                style::text(&t.t("zone.sub"), &["lead"], true).upcast_ref(),
                zone_lang.upcast_ref(),
                zone_card.upcast_ref(),
                zone_menu.upcast_ref(),
                zone_prev_d.upcast_ref(),
                why.upcast_ref(),
                base_box.upcast_ref(),
                zone_note.root.upcast_ref(),
            ],
            znav.upcast_ref(),
            crate::style::SETUP_W,
        );
        stack.add_named(&zone_page, Some(ZONE));

        let ui = Rc::new(StartUi {
            texts,
            client,
            tx,
            stack: stack.clone(),
            welcomed: Cell::new(false),
            net_done: Cell::new(false),
            zone_done: Cell::new(false),
            zone_saving: Cell::new(false),
            resumed: Cell::new(false),
            from_settings: Cell::new(false),
            last: RefCell::new(Value::Null),
            hw_list,
            hw_rows: RefCell::new(Vec::new()),
            hw_key: RefCell::new(String::new()),
            screen: RefCell::new(None),
            screen_slot,
            facts: facts.clone(),
            net_row,
            net_ok,
            no_cable: no_cable.clone(),
            phone_net: RefCell::new(None),
            driver_row,
            driver_btn: driver_btn.clone(),
            driver_id: RefCell::new(String::new()),
            driver_asked: Cell::new(false),
            driver_err: RefCell::new(None),
            net_icon,
            ready: ready.clone(),
            ready_chip,
            rated,
            small,
            welcome_go: welcome_go.clone(),
            net_note,
            wifi_box,
            wifi_list: wifi_list.clone(),
            wifi_rows: RefCell::new(Vec::new()),
            nets: RefCell::new(Vec::new()),
            wifi_note,
            looking: Cell::new(false),
            chosen: RefCell::new(None),
            dlg: RefCell::new(None),
            attempt: RefCell::new(None),
            use_wifi: use_wifi.clone(),
            want_wifi: Cell::new(false),
            net_on,
            net_on_list,
            net_skip: net_skip.clone(),
            net_skip_q,
            net_go: net_go.clone(),
            net_back: net_back.clone(),
            zones,
            places,
            zone_card: zone_card.clone(),
            zone_time,
            zone_off,
            zone_rows: RefCell::new(Vec::new()),
            zone_list: zone_list.clone(),
            zone_search: zone_search.clone(),
            zone_chosen: RefCell::new(None),
            zone_prev,
            zone_prev_d,
            base_box,
            base_local: base_local.clone(),
            base_utc: base_utc.clone(),
            base_unsure: base_unsure.clone(),
            zone_note,
            zone_go: zone_go.clone(),
            zone_cancel: zone_cancel.clone(),
            zone_steps,
        });

        {
            let u = ui.clone();
            driver_btn.connect_clicked(move |_| u.install_driver());
            let u = ui.clone();
            let p = phone_net::PhoneNetUi::new(&ui.texts, move || u.install_driver());
            *ui.phone_net.borrow_mut() = Some(p.clone());
            no_cable.connect_clicked(move |b| p.show(b));
        }
        {
            let u = ui.clone();
            welcome_go.connect_clicked(move |_| {
                u.welcomed.set(true);
                u.open_network(false);
            });
            let u = ui.clone();
            look.connect_clicked(move |_| u.look());
            let u = ui.clone();
            use_wifi.connect_clicked(move |_| {
                u.want_wifi.set(true);
                u.draw_network();
                if u.wifi_rows.borrow().is_empty() {
                    u.look();
                }
            });
            let u = ui.clone();
            net_go.connect_clicked(move |_| {
                if u.from_settings.get() {
                    u.stack.set_visible_child_name("settings");
                } else {
                    u.net_done.set(true);
                    // The next state shows the next step: read it now.
                    let _ = u.tx.send(Msg::Refresh);
                }
            });
            let u = ui.clone();
            net_skip.connect_clicked(move |_| {
                u.net_done.set(true);
                let _ = u.tx.send(Msg::Refresh);
            });
            let u = ui.clone();
            net_back.connect_clicked(move |_| {
                if u.from_settings.get() {
                    u.stack.set_visible_child_name("settings");
                } else {
                    u.welcomed.set(false);
                    u.stack.set_visible_child_name(WELCOME);
                }
            });
            let u = ui.clone();
            wifi_list.connect_row_activated(move |_, r| u.choose(r.index()));
            let u = ui.clone();
            zone_search.connect_search_changed(move |_| u.filter_zones());
            // From the search by keyboard (owner, 0.3.65): Enter takes the
            // first place found, Down goes into the list.
            let (u, card) = (ui.clone(), zone_card.clone());
            zone_search.connect_activate(move |e| {
                if let Some(r) = u.found_zone().filter(|_| !e.text().is_empty()) {
                    u.zone_list.select_row(Some(&r));
                    card.set_active(false);
                    card.grab_focus();
                }
            });
            let down = gtk4::EventControllerKey::new();
            down.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let u = ui.clone();
            down.connect_key_pressed(move |_, key, _, _| {
                match u.found_zone().filter(|_| key == gtk4::gdk::Key::Down) {
                    Some(r) => {
                        r.grab_focus();
                        glib::Propagation::Stop
                    }
                    None => glib::Propagation::Proceed,
                }
            });
            zone_search.add_controller(down);
            {
                // While the list is open the picture steps aside (demo).
                let (menu, search) = (zone_menu.clone(), zone_search.clone());
                let (hero, lang) = (zone_hero.clone(), zone_lang.clone());
                zone_card.connect_toggled(move |c| {
                    let open = c.is_active();
                    menu.set_visible(open);
                    hero.set_visible(!open);
                    lang.set_visible(!open);
                    if open {
                        search.grab_focus();
                    }
                });
            }
            let card = zone_card.clone();
            zone_list.connect_row_activated(move |_, _| {
                card.set_active(false);
                card.grab_focus();
            });
            let u = ui.clone();
            zone_list.connect_row_selected(move |_, r| {
                if let Some(r) = r {
                    let name = r.widget_name().to_string();
                    *u.zone_chosen.borrow_mut() = (name != "UTC").then_some(name);
                    u.draw_zone_preview();
                }
            });
            for b in [&base_local, &base_utc, &base_unsure] {
                let u = ui.clone();
                b.connect_toggled(move |_| u.draw_zone_preview());
            }
            let u = ui.clone();
            zone_cancel.connect_clicked(move |_| u.leave_zone());
            let u = ui.clone();
            zone_go.connect_clicked(move |_| u.save_zone());
        }
        ui
    }

    /// VM tests only (main.rs `setup_press`): Continue or Back on one of
    /// these pages, only when a person could press it. False otherwise.
    pub fn test_press(&self, page: &str, next: bool) -> bool {
        let b = match (page, next) {
            (WELCOME, true) => &self.welcome_go,
            (NETWORK, true) if self.net_skip.is_visible() => &self.net_skip,
            (NETWORK, true) => &self.net_go,
            (NETWORK, false) => &self.net_back,
            (ZONE, true) => &self.zone_go,
            (ZONE, false) => &self.zone_cancel,
            _ => return false,
        };
        if !b.is_sensitive() || !b.is_visible() {
            return false;
        }
        b.emit_clicked();
        true
    }

    /// Resolution and scale on Welcome (set once Settings exist).
    pub fn set_ctx(&self, ctx: crate::dialogs::Ctx) {
        if self.screen.borrow().is_none() {
            let rows = crate::display::ScreenRows::compact(&ctx);
            rows.update(&self.last.borrow());
            // Demo 0.28: Appearance, Language, Text size.
            self.facts
                .insert(&crate::display::appearance::look_row(&ctx, "disp.look"), 3);
            self.facts
                .append(&crate::display::appearance::size_row(&ctx, &rows));
            self.screen_slot.append(&rows.group);
            self.screen.replace(Some(rows));
        }
    }

    /// Setup steps 1 to 3 on the stick or a new installed disk: shows
    /// Welcome, Network or the time zone while not done; false once all
    /// are done.
    pub fn show(&self) -> bool {
        let visible = self.stack.visible_child_name();
        let Some(want) = early_page(
            self.welcomed.get(),
            self.net_done.get(),
            self.zone_done.get(),
        ) else {
            return false;
        };
        if visible.as_deref() != Some(want) {
            if want == NETWORK {
                self.open_network(false);
            } else if want == ZONE {
                self.open_zone(false);
            } else {
                self.from_settings.set(false);
                self.stack.set_visible_child_name(want);
                // The state came before the page showed: fill the rows now,
                // not at the next change.
                self.draw_welcome();
            }
        }
        true
    }

    /// The screen restarted while an install or keep-running job exists:
    /// Welcome and Network count as done (once, so Back still reaches
    /// Network), and the job's progress or failure stays on screen
    /// (review S4, 2026-11-28).
    pub fn resume_job(&self) {
        if !self.resumed.replace(true) {
            self.welcomed.set(true);
            self.net_done.set(true);
            self.zone_done.set(true);
        }
    }

    /// A click on the Welcome step's dot: Welcome again, then Network.
    pub fn back_to_welcome(&self) {
        self.welcomed.set(false);
        self.net_done.set(false);
        self.zone_done.set(false);
        self.from_settings.set(false);
        self.stack.set_visible_child_name(WELCOME);
    }

    /// Back to the Network step (from the time zone, or its dot).
    pub fn back_to_network(&self) {
        self.net_done.set(false);
        self.zone_done.set(false);
        self.open_network(false);
    }

    /// Back from the install choice to the time zone step.
    pub fn back_to_zone(&self) {
        self.zone_done.set(false);
        self.open_zone(false);
    }

    /// The Network page, from the setup or from Settings.
    pub fn open_network(&self, from_settings: bool) {
        self.from_settings.set(from_settings);
        let t = &self.texts;
        style::set_button_text(
            &self.net_go,
            &t.t(if from_settings {
                "common.done"
            } else {
                "common.continue"
            }),
        );
        self.net_back.set_visible(true);
        if let Some(p) = self.stack.child_by_name(NETWORK) {
            style::show_steps(&p, !from_settings);
        }
        self.want_wifi.set(false);
        self.stack.set_visible_child_name(NETWORK);
        self.draw_network();
        if self.wifi_box.is_visible() && self.wifi_rows.borrow().is_empty() {
            self.look();
        }
    }

    /// Every state: redraw what is showing.
    pub fn update(&self, w: &Value) {
        *self.last.borrow_mut() = w.clone();
        let phone = self.phone_net.borrow().clone();
        if let Some(p) = phone {
            p.update(w);
        }
        let screen = self.screen.borrow().clone();
        if let Some(s) = screen {
            s.update(w);
        }
        // Count only the steps this person will see (no place step on an
        // installed system; encryption is not chosen yet).
        let of = crate::setup::steps_total(crate::setup::place_shown(w), false);
        for (n, name, key) in [
            (1, WELCOME, "step.1"),
            (2, NETWORK, "step.2"),
            (crate::setup::ZONE_STEP, ZONE, "setup.name.zone"),
        ] {
            if let Some(p) = self.stack.child_by_name(name) {
                style::set_steps(
                    &p,
                    n,
                    of,
                    &crate::setup::step_words(&self.texts, n, of, key),
                );
            }
        }
        match self.stack.visible_child_name().as_deref() {
            Some(WELCOME) => self.draw_welcome(),
            // The check of the memory ended after "Continue": it stops
            // here all the same, where the reason stands.
            Some(NETWORK | ZONE)
                if !self.from_settings.get() && start::too_small(&start::checks(w).0) =>
            {
                self.stack.set_visible_child_name(WELCOME);
                self.draw_welcome();
            }
            Some(NETWORK) => self.draw_network(),
            Some(ZONE) => self.draw_zone_preview(),
            _ => {}
        }
    }

    fn draw_welcome(&self) {
        let w = self.last.borrow();
        let t = &self.texts;
        let (checks, pending) = start::checks(&w);
        let rating = start::rating(&w);
        let key = format!("{checks:?}{pending}{rating:?}");
        if *self.hw_key.borrow() != key {
            for (r, inside) in self.hw_rows.borrow_mut().drain(..) {
                if inside {
                    self.ready.remove(&r);
                } else {
                    self.hw_list.remove(&r);
                }
            }
            let mut rows = self.hw_rows.borrow_mut();
            if pending {
                let r = row(&t.t("hw.checking"), "view-refresh-symbolic", Tone::Grey);
                self.hw_list.append(&r);
                rows.push((r, false));
            }
            for c in &checks {
                let k = format!("hw.item.{}", c.id);
                let name = text(t, &k, &c.item);
                let (icon, tone) = match c.status.as_str() {
                    "ok" => ("object-select-symbolic", Tone::Ok),
                    "warn" => ("dialog-warning-symbolic", Tone::Warn),
                    "bad" => ("dialog-error-symbolic", Tone::Bad),
                    _ => ("dialog-information-symbolic", Tone::Blue),
                };
                let r = row(&name, icon, tone);
                let mut sub = c.value.clone();
                let wrong = start::wrong(c);
                // Details stay short: the advice only where something is
                // wrong (no "security chip: none" lecture for everyone).
                if wrong {
                    let advice = text(t, &format!("hw.note.{}", c.id), &c.advice);
                    if !advice.is_empty() {
                        if !sub.is_empty() {
                            sub.push_str(" · ");
                        }
                        sub.push_str(&advice);
                    }
                }
                r.set_subtitle(&glib::markup_escape_text(&sub));
                if wrong {
                    self.hw_list.append(&r);
                } else {
                    self.ready.add_row(&r);
                }
                rows.push((r, !wrong));
            }
            // The hardware rating (ADR 0050, demo 0.28): in Details; a row
            // of its own when it is below 2 (setup still goes on).
            if let Some(r) = &rating {
                let row = rating_row(t, r);
                if r.not_recommended {
                    self.hw_list.append(&row);
                } else {
                    self.ready.add_row(&row);
                }
                rows.push((row, !r.not_recommended));
            }
            self.hw_list
                .set_visible(rows.iter().any(|(_, inside)| !inside));
            // Ready unless a check failed; the details are there either way.
            let bad = checks.iter().any(|c| c.status == "bad");
            (if bad || pending {
                Tone::Grey
            } else {
                Tone::Blue
            })
            .apply(&self.ready_chip);
            // The word of the rating at the end; a poor one has a row of
            // its own above.
            match rating.as_ref().filter(|r| r.score > 3) {
                Some(r) => {
                    self.rated.label.set_label(&t.t(&r.label));
                    self.rated.root.set_visible(!bad && !pending);
                }
                None => self.rated.root.set_visible(false),
            }
            *self.hw_key.borrow_mut() = key;
        }
        // Too little memory (under 4 GB): nothing goes on.
        let small = start::too_small(&checks);
        self.small.set(&if small {
            // The title has no full stop of its own (it is a heading).
            let title = t.t("welcome.toosmall.title");
            let stop = if title.ends_with(['.', '!', '?']) {
                ""
            } else {
                "."
            };
            format!("{title}{stop} {}", t.t("welcome.toosmall.sub"))
        } else {
            String::new()
        });
        self.welcome_go.set_sensitive(!small);
        let (icon, value) = match start::net(&w) {
            Net::Cable => ("network-wired-symbolic", t.t("hw.net.cable")),
            Net::Wifi(_) => (
                "network-wireless-symbolic",
                format!("{} {}", t.t("hw.net.wifi"), t.t("hw.net.wifi.sub")),
            ),
            Net::Waiting => ("network-wired-symbolic", t.t("net.waiting_address")),
            // Owner 2026-12-12: a Wi-Fi card with a working driver is good
            // news even before a network is chosen.
            Net::None { wifi_present: true } => (
                "network-wireless-symbolic",
                text(
                    t,
                    "hw.net.wifiready",
                    "Wi-Fi works. Choose your network on the next page.",
                ),
            ),
            // A known chip without its driver says so (UX strategy 0.2.89).
            Net::None { .. } if driver_missing(&w) => {
                ("network-offline-symbolic", t.t("hw.net.needsdriver"))
            }
            Net::None { .. } => ("network-offline-symbolic", t.t("hw.net.none")),
        };
        self.net_row.set_subtitle(&glib::markup_escape_text(&value));
        style::set_icon(&self.net_icon, icon);
        let ready = matches!(
            start::net(&w),
            Net::Cable | Net::Wifi(_) | Net::None { wifi_present: true }
        ) && !driver_missing(&w);
        (if ready { Tone::Ok } else { Tone::Warn }).apply(&self.net_icon);
        self.net_ok.set_visible(ready);
        self.draw_driver(&w);
        // No network: the line under "This computer is ready" says a cable
        // lets ALP-OS install Wi-Fi drivers (older MacBooks) and more
        // (owner 2026-12-12); one line, so page one still fits 1366 x 768.
        // Only when no Wi-Fi card works, or a known card misses its driver.
        let cable_note = match start::net(&w) {
            Net::None { wifi_present } => !wifi_present || driver_missing(&w),
            _ => false,
        };
        self.no_cable.set_visible(cable_note);
        self.ready
            .set_subtitle(&glib::markup_escape_text(&if cable_note {
                text(
                    t,
                    "welcome.cable.d",
                    "Wi-Fi not working? Connect a network cable: ALP-OS can then install Wi-Fi drivers and more.",
                )
            } else {
                start::computer_line(&w, t)
            }));
    }

    fn draw_network(&self) {
        let w = self.last.borrow().clone();
        let t = &self.texts;
        let net = start::net(&w);
        let (kind, line) = match &net {
            Net::Cable => (
                "ok",
                text(t, "net.cable.ok", "You're connected with a cable."),
            ),
            Net::Wifi(name) => ("ok", t.fill("net.connected", &[("name", name)])),
            Net::Waiting => ("warn", t.t("net.waiting_address")),
            Net::None {
                wifi_present: false,
            } => ("warn", t.t("net.nowifi")),
            Net::None { .. } => ("", String::new()),
        };
        let on = kind == "ok";
        self.net_note.say(kind, if on { "" } else { &line });
        self.net_on.set_title(&glib::markup_escape_text(&line));
        self.net_on.set_subtitle(&if net == Net::Cable {
            t.t("net.sub")
        } else {
            String::new()
        });
        self.net_on_list.set_visible(on);
        let wifi_present = w["network"]["wifi_present"].as_bool().unwrap_or(false);
        // Cable first: the Wi-Fi list only when asked for (UX P1-5).
        let cable = net == Net::Cable;
        let list = wifi_present && (!cable || self.want_wifi.get());
        self.wifi_box.set_visible(list);
        self.use_wifi.set_visible(wifi_present && cable && !list);
        let online = matches!(net, Net::Cable | Net::Wifi(_));
        let skip = !online && !self.from_settings.get();
        self.net_skip.set_visible(skip);
        self.net_skip_q.set_visible(skip);
        self.net_go.set_sensitive(!skip);
        let ours = self
            .attempt
            .borrow()
            .as_ref()
            .map(|(_, sent)| sent.elapsed().as_secs());
        let Some(secs) = ours else {
            return;
        };
        let dlg = self.dlg.borrow().clone();
        let Some((state, msg)) = start::our_wifi_job(&w, secs) else {
            // Taken on long ago and nothing about it: alpd started anew, and
            // the end of it was never seen.
            if secs > JOIN_UNKNOWN_SECS {
                self.attempt.replace(None);
                let why = t.t("err.wifi.failed");
                match &dlg {
                    Some(d) => d.failed(&why),
                    None => self.wifi_note.say("bad", &why),
                }
            }
            return;
        };
        match state.as_str() {
            "running" | "cancelling" => {
                if let Some(d) = &dlg {
                    d.busy(&msg);
                }
            }
            "failed" => {
                self.attempt.replace(None);
                match &dlg {
                    Some(d) => d.failed(&msg),
                    None => self.wifi_note.say("bad", &msg),
                }
            }
            _ => {
                self.attempt.replace(None);
                // Taken before close: "closed" clears the slot itself.
                let d = self.dlg.borrow_mut().take();
                if let Some(d) = d {
                    d.dialog.close();
                }
                let mut s = t.t("net.wifi.connected");
                if w["network"]["wpa3_off"].as_bool() == Some(true) {
                    s = format!("{s} {}", t.t("net.wifi.wpa2"));
                }
                self.wifi_note.say("ok", &s);
                // Read the list again so the joined network shows its check.
                self.look_quiet();
            }
        }
    }

    fn look(&self) {
        if self.looking.get() {
            return;
        }
        self.wifi_note.wait(&self.texts.t("net.wifi.looking"));
        self.look_quiet();
    }

    /// Reads the list again without "Looking…" (after a join).
    fn look_quiet(&self) {
        if self.looking.replace(true) {
            return;
        }
        let (c, tx) = (self.client.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Start(StartMsg::Networks(c.get("live/wifi/networks"))));
        });
    }

    fn choose(self: &Rc<Self>, i: i32) {
        let Some(n) = self.nets.borrow().get(i as usize).cloned() else {
            return;
        };
        let t = &self.texts;
        match n.security.as_str() {
            "8021x" => {
                self.wifi_note.say("bad", &t.t("net.wifi.enterprise"));
                return;
            }
            "psk" | "open" => {}
            _ => {
                self.wifi_note.say("bad", &t.t("net.wifi.wep"));
                return;
            }
        }
        if self.attempt.borrow().is_some() {
            // Still joining: one at a time (alpd says the same).
            return;
        }
        self.wifi_note.set("");
        let d = WifiDlg::new(t, &n);
        {
            let u = self.clone();
            let go = move || u.join();
            let go = Rc::new(go);
            let g = go.clone();
            d.go.connect_clicked(move |_| g());
            d.entry.connect_activate(move |_| go());
            let u = self.clone();
            d.dialog.connect_closed(move |c| {
                // Only this window's slot (a newer one may be open).
                if let Ok(mut slot) = u.dlg.try_borrow_mut()
                    && slot.as_ref().is_some_and(|x| &x.dialog == c)
                {
                    *slot = None;
                }
            });
        }
        d.dialog.present(Some(&self.stack));
        let saved = d.saved.get();
        if n.security != "open" && !saved {
            d.entry.grab_focus();
        }
        *self.chosen.borrow_mut() = Some(n);
        self.dlg.replace(Some(d));
        if saved {
            self.join();
        }
    }

    /// Connect: the typed password stays in its field (shown greyed while
    /// alpd works) until the network is joined; on a failure it is still
    /// there to correct.
    fn join(&self) {
        let Some(n) = self.chosen.borrow().clone() else {
            return;
        };
        let Some(d) = self.dlg.borrow().clone() else {
            return;
        };
        if self.attempt.borrow().is_some() {
            return;
        }
        let saved = d.saved.get();
        let pw = Zeroizing::new(d.entry.text().to_string());
        if n.security != "open" && pw.is_empty() && !saved {
            d.entry.grab_focus();
            return;
        }
        d.busy(&self.texts.fill("net.wifi.connecting", &[("name", &n.ssid)]));
        self.attempt.replace(Some((n.ssid.clone(), Instant::now())));
        let (c, tx) = (self.client.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let r = c.post(
                "live/wifi/connect",
                &json!({"ssid": n.ssid, "password": pw.as_str(), "saved": saved}),
            );
            let _ = tx.send(Msg::Start(StartMsg::Joined(r)));
        });
    }

    fn show_networks(&self, nets: &[WifiNet]) {
        let t = &self.texts;
        for r in self.wifi_rows.borrow_mut().drain(..) {
            self.wifi_list.remove(&r);
        }
        let mut rows = self.wifi_rows.borrow_mut();
        for n in nets {
            let icon = match n.signal {
                4 => "network-wireless-signal-excellent-symbolic",
                3 => "network-wireless-signal-good-symbolic",
                2 => "network-wireless-signal-ok-symbolic",
                _ => "network-wireless-signal-weak-symbolic",
            };
            let r = row(&glib::markup_escape_text(&n.ssid), icon, Tone::Blue);
            let mut sub = t.fill("net.wifi.signal", &[("n", &n.signal.to_string())]);
            if n.security == "open" {
                sub = format!("{} · {sub}", t.t("net.wifi.open"));
            }
            r.set_subtitle(&glib::markup_escape_text(&sub));
            r.set_activatable(true);
            if n.connected {
                // "Connected" is said once, at the top; here a check.
                let ok = style::chip("object-select-symbolic", Tone::Ok, 16);
                style::name(&ok, &t.fill("net.connected", &[("name", &n.ssid)]));
                r.add_suffix(&ok);
            } else if n.security != "open" {
                r.add_suffix(&style::icon("system-lock-screen-symbolic", 16));
            }
            self.wifi_list.append(&r);
            rows.push(r);
        }
        *self.nets.borrow_mut() = nets.to_vec();
        self.wifi_list.set_visible(!rows.is_empty());
        let online = matches!(start::net(&self.last.borrow()), Net::Wifi(_) | Net::Cable);
        if rows.is_empty() {
            self.wifi_note.say("warn", &t.t("net.wifi.none"));
        } else if online {
            // Connected: the top note says so; a join's own words (such as
            // the WPA2 note) stay.
            if self.wifi_note.label.label() == t.t("net.wifi.looking") {
                self.wifi_note.set("");
            }
        } else {
            self.wifi_note.say("", &t.t("net.wifi.tap"));
        }
    }

    /// The time-zone page (nothing changes before Confirm).
    pub fn open_zone(&self, from_settings: bool) {
        self.from_settings.set(from_settings);
        let clock = start::clock(&self.last.borrow());
        if self.zone_rows.borrow().is_empty() {
            self.fill_zones();
        } else if let Some(c) = clock {
            // Summer time, or a clock that was wrong: as it is now.
            for (z, _, hint) in self.zone_rows.borrow().iter() {
                let zone = (z != "UTC").then_some(z.as_str());
                hint.set_label(&offset_text(offset_min(zone, c.now as i64)));
            }
        }
        // An answer that was not confirmed is not kept.
        for b in [&self.base_local, &self.base_utc, &self.base_unsure] {
            b.set_active(false);
        }
        let zone = start::clock(&self.last.borrow()).and_then(|c| c.zone);
        *self.zone_chosen.borrow_mut() = zone.clone();
        let want = zone.unwrap_or_else(|| "UTC".into());
        self.zone_search.set_text("");
        self.filter_zones();
        for (z, r, _) in self.zone_rows.borrow().iter() {
            if *z == want {
                self.zone_list.select_row(Some(r));
                r.grab_focus();
            }
        }
        self.zone_note.set("");
        self.zone_go.set_sensitive(true);
        self.draw_zone_preview();
        // In the setup a step like the others: Back and Continue.
        let t = &self.texts;
        let (back, go) = if from_settings {
            ("common.cancel", "zone.confirm")
        } else {
            ("common.back", "common.continue")
        };
        style::set_button_text(&self.zone_cancel, &t.t(back));
        style::set_button_text(&self.zone_go, &t.t(go));
        self.zone_steps.set_visible(!from_settings);
        self.zone_card.set_active(false);
        self.stack.set_visible_child_name(ZONE);
        self.zone_card.grab_focus();
    }

    fn place(&self, zone: Option<&str>) -> String {
        zone.and_then(|z| self.places.get(z).cloned())
            .unwrap_or_else(|| start::zone_name(zone))
    }

    fn fill_zones(&self) {
        let now = start::clock(&self.last.borrow()).map_or(0, |c| c.now as i64);
        let mut rows = self.zone_rows.borrow_mut();
        for z in std::iter::once("UTC".to_string()).chain(self.zones.iter().cloned()) {
            let zone = (z != "UTC").then_some(z.as_str());
            let off = offset_text(offset_min(zone, now));
            let line = gtk4::Box::builder()
                .spacing(style::px(12))
                .margin_top(style::px(8))
                .margin_bottom(style::px(8))
                .margin_start(style::px(12))
                .margin_end(style::px(12))
                .build();
            line.append(
                &gtk4::Label::builder()
                    .label(self.place(zone))
                    .xalign(0.0)
                    .hexpand(true)
                    .build(),
            );
            let hint = gtk4::Label::builder()
                .label(&off)
                .css_classes(["dim-label"])
                .build();
            line.append(&hint);
            let r = gtk4::ListBoxRow::builder().child(&line).name(&z).build();
            self.zone_list.append(&r);
            rows.push((z, r, hint));
        }
    }

    fn filter_zones(&self) {
        let q = self.zone_search.text().to_string();
        for (z, r, hint) in self.zone_rows.borrow().iter() {
            let name = format!("{z} {}", self.place(Some(z)));
            r.set_visible(start::zone_matches(&name, &hint.label(), &q));
        }
    }

    /// The first place the search leaves. The list is filtered now: the
    /// entry says "changed" a moment after the last key.
    fn found_zone(&self) -> Option<gtk4::ListBoxRow> {
        self.filter_zones();
        let rows = self.zone_rows.borrow();
        let row = rows.iter().find(|(_, r, _)| r.get_visible());
        row.map(|(_, r, _)| r.clone())
    }

    /// Keyboard test (keywalk.rs): a place searched for and taken with
    /// Enter, and reached with Down. The zone page is open.
    #[cfg(test)]
    pub fn test_zone_by_keyboard(&self) {
        self.zone_card.set_active(true);
        self.zone_search.set_text("tokyo");
        self.zone_search.emit_by_name::<()>("activate", &[]);
        assert_eq!(self.zone_chosen.borrow().as_deref(), Some("Asia/Tokyo"));
        assert!(!self.zone_card.is_active(), "the list stayed open");
        self.zone_card.set_active(true);
        self.zone_search.set_text("paris");
        let all = self.zone_search.observe_controllers();
        let down = (0..all.n_items())
            .filter_map(|i| all.item(i).and_downcast::<gtk4::EventControllerKey>())
            .any(|c| {
                let none = gtk4::gdk::ModifierType::empty();
                c.emit_by_name::<bool>("key-pressed", &[&gtk4::gdk::Key::Down, &116u32, &none])
            });
        assert!(down, "Down did not leave the search");
        let at = self.zone_list.focus_child();
        assert_eq!(at.map(|r| r.widget_name()).as_deref(), Some("Europe/Paris"));
        self.zone_card.set_active(false);
        self.zone_search.set_text("");
        self.filter_zones();
    }

    /// The hardware clock read back as it came (before an earlier
    /// "local time" answer moved it).
    fn raw_now(&self) -> Option<(i64, bool, Option<String>)> {
        let c = start::clock(&self.last.borrow())?;
        let now = c.now as i64;
        let raw = if c.base.as_deref() == Some("local") {
            now + offset_min(c.zone.as_deref(), now) * 60
        } else {
            now
        };
        Some((raw, c.synced, c.base))
    }

    /// Ask which time is right: not from the internet yet, and the chosen
    /// zone is not UTC (a computer that also runs Windows keeps local time).
    fn ask_base(&self) -> bool {
        let chosen = self.zone_chosen.borrow().clone();
        self.raw_now()
            .is_some_and(|(raw, synced, _)| !synced && offset_min(chosen.as_deref(), raw) != 0)
    }

    fn draw_zone_preview(&self) {
        let t = &self.texts;
        let chosen = self.zone_chosen.borrow().clone();
        let Some((raw, synced, base)) = self.raw_now() else {
            // No clock yet: there is nothing to confirm.
            self.zone_go.set_sensitive(false);
            return;
        };
        self.zone_prev.set_label(&self.place(chosen.as_deref()));
        let (time, off) = at(raw, chosen.as_deref())
            .map(|d| {
                (
                    d.format("%H:%M").map(String::from).unwrap_or_default(),
                    offset_text(d.utc_offset().as_minutes()),
                )
            })
            .unwrap_or_default();
        self.zone_time.set_label(&time);
        self.zone_off.set_label(&off);
        let ask = self.ask_base();
        self.base_box.set_visible(ask);
        if ask {
            self.base_local.set_label(Some(&wall(raw, None)));
            self.base_utc.set_label(Some(&wall(raw, chosen.as_deref())));
            if !self.base_local.is_active()
                && !self.base_utc.is_active()
                && !self.base_unsure.is_active()
            {
                match base.as_deref() {
                    Some("local") => self.base_local.set_active(true),
                    Some("utc") => self.base_utc.set_active(true),
                    _ => {}
                }
            }
            self.zone_prev_d.set_label("");
            self.zone_go.set_sensitive(
                !self.zone_saving.get()
                    && (self.base_local.is_active()
                        || self.base_utc.is_active()
                        || self.base_unsure.is_active()),
            );
        } else {
            let now = start::clock(&self.last.borrow())
                .map_or(raw, |c| if c.synced { c.now as i64 } else { raw });
            self.zone_prev_d.set_label(&format!(
                "{} · {}",
                wall(now, chosen.as_deref()),
                t.t(if synced {
                    "zone.prev.synced"
                } else {
                    "zone.prev.unsure"
                })
            ));
            self.zone_go.set_sensitive(!self.zone_saving.get());
        }
    }

    fn save_zone(&self) {
        let chosen = self.zone_chosen.borrow().clone();
        let Some(c) = start::clock(&self.last.borrow()) else {
            return;
        };
        if self.zone_saving.replace(true) {
            return;
        }
        self.zone_cancel.set_sensitive(false);
        let ask = self.ask_base();
        let local = ask && self.base_local.is_active();
        let set_zone = chosen != c.zone;
        let set_base = !c.synced && (ask || c.base.as_deref() == Some("local"));
        self.zone_go.set_sensitive(false);
        let (cl, tx) = (self.client.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let mut r = Ok(Value::Null);
            if set_zone {
                r = cl.post("live/prefs", &json!({"time_zone": chosen}));
            }
            if r.is_ok() && set_base {
                r = cl.post("live/clock/base", &json!({"local": local}));
            }
            let _ = tx.send(Msg::Start(StartMsg::ZoneSaved(r)));
        });
    }

    /// Cancel (Settings) or Back (setup: the Network step).
    fn leave_zone(&self) {
        if self.from_settings.get() {
            self.stack.set_visible_child_name("settings");
        } else {
            self.back_to_network();
        }
    }

    /// The Install row for a known Wi-Fi chip without its driver: only with
    /// a network (a cable), during setup no password is asked (ADR 0042).
    fn draw_driver(&self, w: &Value) {
        let t = &self.texts;
        let missing = w["network"]["drivers"].as_array().and_then(|a| {
            a.iter()
                .find(|d| !d["installed"].as_bool().unwrap_or(true))
                .cloned()
        });
        let job = &w["network"]["drivers_job"];
        let state = job["state"].as_str().unwrap_or("");
        let online = w["network"]["online"].as_bool().unwrap_or(false);
        let Some(d) = missing.filter(|_| online || state == "running") else {
            // Installed now (or no known chip): the row goes.
            self.driver_row
                .set_visible(state == "done" && self.driver_row.is_visible());
            if state == "done" {
                self.driver_row
                    .set_subtitle(&glib::markup_escape_text(&text(
                        t,
                        "drivers.done",
                        "Wi-Fi works now. Choose your network on the next page.",
                    )));
                self.driver_btn.set_visible(false);
            }
            return;
        };
        let name = d["name"].as_str().unwrap_or_default();
        *self.driver_id.borrow_mut() = d["pci_id"].as_str().unwrap_or_default().to_string();
        self.driver_row.set_title(&glib::markup_escape_text(
            &t.fill("drivers.found", &[("name", name)]),
        ));
        let driver_err = self.driver_err.borrow().clone();
        let sub = if state == "running" {
            job["message"].as_str().unwrap_or_default().to_string()
        } else if let Some(e) = driver_err {
            e
        } else if state == "failed" {
            job["message"].as_str().unwrap_or_default().to_string()
        } else {
            d["limits"].as_str().unwrap_or_default().to_string()
        };
        self.driver_row
            .set_subtitle(&glib::markup_escape_text(&sub));
        self.driver_btn.set_visible(true);
        self.driver_btn
            .set_sensitive(state != "running" && !self.driver_asked.get());
        self.driver_row.set_visible(true);
    }

    fn install_driver(&self) {
        if self.driver_asked.replace(true) {
            return;
        }
        *self.driver_err.borrow_mut() = None;
        self.driver_btn.set_sensitive(false);
        let id = self.driver_id.borrow().clone();
        let (c, tx) = (self.client.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let r = c.post("live/drivers/install", &json!({ "pci_id": id }));
            let _ = tx.send(Msg::Start(StartMsg::Driver(r)));
        });
    }

    pub fn handle(&self, m: StartMsg) {
        let err = |e: &ApiError| self.texts.err(&e.key, &e.message);
        match m {
            StartMsg::Networks(r) => {
                self.looking.set(false);
                match r {
                    Ok(v) => self.show_networks(&start::networks(&v)),
                    Err(e) => {
                        self.show_networks(&[]);
                        self.wifi_note.say("bad", &err(&e));
                    }
                }
            }
            StartMsg::Driver(r) => {
                self.driver_asked.set(false);
                let _ = self.tx.send(Msg::Refresh);
                let why = r.err().map(|e| err(&e));
                *self.driver_err.borrow_mut() = why.clone();
                let phone = self.phone_net.borrow().clone();
                if let (Some(p), Some(why)) = (phone, why) {
                    p.refused(why);
                }
                let w = self.last.borrow().clone();
                self.draw_driver(&w);
            }
            StartMsg::Joined(r) => {
                // Accepted: the state's job tells the rest (draw_network).
                if let Err(e) = r {
                    self.attempt.replace(None);
                    let dlg = self.dlg.borrow().clone();
                    match dlg {
                        Some(d) => d.failed(&err(&e)),
                        None => self.wifi_note.say("bad", &err(&e)),
                    }
                }
            }
            StartMsg::ZoneSaved(r) => {
                self.zone_saving.set(false);
                self.zone_cancel.set_sensitive(true);
                match r {
                    Ok(_) => {
                        // Another page by now (a lock): it stays there.
                        if self.stack.visible_child_name().as_deref() != Some(ZONE) {
                        } else if self.from_settings.get() {
                            self.stack.set_visible_child_name("settings");
                        } else {
                            // The next state shows the next step.
                            self.zone_done.set(true);
                        }
                        let _ = self.tx.send(Msg::Refresh);
                    }
                    Err(e) => {
                        self.zone_go.set_sensitive(true);
                        self.zone_note.say("bad", &err(&e));
                        // The zone may be saved already, only the clock not.
                        let _ = self.tx.send(Msg::Refresh);
                    }
                }
            }
        }
    }
}

/// The Wi-Fi password, asked in a small window over the list (UX P1-5).
struct WifiDlg {
    dialog: adw::Dialog,
    entry: gtk4::PasswordEntry,
    go: gtk4::Button,
    spin: gtk4::Spinner,
    status: gtk4::Label,
    work: gtk4::Box,
    note: style::Note,
    /// The password box, hidden while the stored password is tried.
    field: gtk4::Box,
    saved: Cell<bool>,
}

impl WifiDlg {
    fn new(t: &Texts, n: &WifiNet) -> Rc<Self> {
        let open = n.security == "open";
        let saved = !open && n.known && !n.connected;
        let title = t.fill("net.wifi.open.title", &[("name", &n.ssid)]);
        let entry = gtk4::PasswordEntry::builder()
            .show_peek_icon(true)
            .hexpand(true)
            .visible(!open)
            .build();
        style::name(&entry, &t.t("net.wifi.password.label"));
        let col = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .margin_top(style::px(20))
            .margin_bottom(style::px(20))
            .margin_start(style::px(24))
            .margin_end(style::px(24))
            .build();
        col.append(&style::text(&title, &["title-3"], false));
        let field = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        field.set_visible(!saved);
        if open {
            col.append(&style::Note::new("warn", &t.t("net.wifi.open.note")).root);
        } else {
            field.append(&style::field(&t.t("net.wifi.password.label"), &entry));
            col.append(&field);
            col.append(&style::text(
                &text(
                    t,
                    "net.wifi.remember.pc",
                    "ALPArchive remembers the password, so next time it connects by itself.",
                ),
                &["dim-label"],
                false,
            ));
        }
        let spin = gtk4::Spinner::new();
        let status = style::text("", &[], true);
        let work = gtk4::Box::builder()
            .spacing(style::px(12))
            .halign(gtk4::Align::Center)
            .visible(false)
            .build();
        work.append(&spin);
        work.append(&status);
        col.append(&work);
        let note = style::Note::new("bad", "");
        col.append(&note.root);
        let go = style::button(
            "network-wireless-symbolic",
            &t.t("net.wifi.connect"),
            &["suggested-action"],
        );
        let cancel = gtk4::Button::builder()
            .label(t.t("common.cancel"))
            .css_classes(["flat"])
            .build();
        let buttons = gtk4::Box::builder()
            .spacing(style::px(8))
            .halign(gtk4::Align::End)
            .build();
        buttons.append(&cancel);
        buttons.append(&go);
        col.append(&buttons);
        let dialog = adw::Dialog::builder()
            .title(&title)
            .content_width(style::px(460))
            .child(&col)
            .default_widget(&go)
            .build();
        let d = dialog.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(d) = d.upgrade() {
                d.close();
            }
        });
        Rc::new(WifiDlg {
            dialog,
            entry,
            go,
            spin,
            status,
            work,
            note,
            field,
            saved: Cell::new(saved),
        })
    }

    /// alpd is joining: a spinner and its words; the form waits.
    fn busy(&self, msg: &str) {
        self.note.set("");
        self.entry.set_sensitive(false);
        self.go.set_sensitive(false);
        self.status.set_label(msg);
        self.spin.start();
        self.work.set_visible(true);
    }

    /// The join failed: say why; the password is still there to correct.
    fn failed(&self, msg: &str) {
        self.spin.stop();
        self.work.set_visible(false);
        self.entry.set_sensitive(true);
        self.go.set_sensitive(true);
        self.note.say("bad", msg);
        // The stored password did not work: ask for it.
        if self.saved.replace(false) {
            self.field.set_visible(true);
        }
        if self.entry.is_visible() {
            self.entry.grab_focus();
        }
    }
}

/// A stored password is tried without asking; when it fails, the field comes.
#[cfg(test)]
pub(crate) fn test_saved_network(t: &Texts) {
    let n = WifiNet {
        ssid: "Home".into(),
        security: "psk".into(),
        signal: 4,
        connected: false,
        known: true,
    };
    let d = WifiDlg::new(t, &n);
    assert!(d.saved.get() && !d.field.get_visible());
    d.failed("no");
    assert!(!d.saved.get() && d.field.get_visible());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_early_pages_follow_the_answers_only() {
        assert_eq!(early_page(false, false, false), Some(WELCOME));
        assert_eq!(early_page(true, false, false), Some(NETWORK));
        assert_eq!(early_page(true, true, false), Some(ZONE));
        // The time zone confirmed: on to the place step.
        assert_eq!(early_page(true, true, true), None);
    }
}
