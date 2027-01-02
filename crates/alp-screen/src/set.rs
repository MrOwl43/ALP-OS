// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the settings pages and the flows behind them read from alpd's state
//! (the 0.2.7 console's `normalize()` and `settings()`, without any GTK):
//! phones, password and recovery, the archive disk, display preferences,
//! the family chain, the disk list, the files on other disks, reminders for
//! skipped setup steps, and the list of messages behind the (i). Kept free
//! of drawing so it can be tested; the pages only show what it gives.

use serde_json::Value;

/// A server capability announced in `features` (`has("clock_sync")`).
pub fn has(w: &Value, feature: &str) -> bool {
    w["features"]
        .as_array()
        .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(feature)))
}

fn s(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string)
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(s).collect())
        .unwrap_or_default()
}

/// A sign-in to the photo service that belongs to no paired phone: the
/// Immich app in compatibility mode, or a phone signed in before alpd could
/// tell (ADR 0033 §17). A paired phone's sign-ins show on its [`Paired`] row.
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub os: String,
    pub kind: String,
    /// RFC 3339, when the phone last backed up.
    pub last_seen: Option<String>,
}

/// A phone paired with the ALPArchive app.
#[derive(Debug, Clone, PartialEq)]
pub struct Paired {
    pub serial: String,
    pub name: String,
    pub model: String,
    /// It can use remote access (its app sent a tunnel id, ADR 0033).
    pub remote: bool,
    /// When it was paired (RFC 3339, alpd's `added`): tells apart phones
    /// of the same name, such as one phone paired twice.
    pub added: Option<String>,
    /// Fully connected: it also signed in to the photo service.
    pub connected: bool,
    /// RFC 3339, when its sign-in was last used.
    pub last_seen: Option<String>,
    /// `soon` or `ended`: its certificate, so pair it again.
    pub pair_again: Option<String>,
}

/// Remote access (feature `tunnel`, ADR 0033): the switch and its status.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Remote {
    pub on: bool,
    /// The family's own relay ("" when ALPArchive's).
    pub relay: String,
    /// `off`, `starting`, `online`, `relay_unreachable`, `locked` (on, the
    /// archive is not open yet) or `no_relay`.
    pub status: String,
    pub phones: u64,
}

/// The wrong relay addresses in a row after which the switch goes back off
/// (and asks for the password again).
pub const RELAY_TRIES: u32 = 5;

/// Whether `s` can be a relay address worth asking the home about: https and
/// a host, plain characters only (alpd and `alp-live-tls` check it again).
pub fn relay_looks_ok(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', ':']).next().unwrap_or("");
    s.len() <= 200
        && !host.is_empty()
        && !host.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".:/_-".contains(&b))
}

/// What the person's relay entry may do next ("Check Relay", then the check
/// mark turns remote access on): the wrong tries so far and the address that
/// passed the check. Pure, so it is tested without a screen.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RelayFlow {
    fails: u32,
    checked: Option<String>,
}

/// What a wrong address leads to.
#[derive(Debug, PartialEq, Eq)]
pub enum Strike {
    /// Say "relay address invalid, try again."
    TryAgain,
    /// [`RELAY_TRIES`] wrong ones: switch off, the password is needed again.
    SwitchOff,
}

impl RelayFlow {
    /// A wrong address (empty, not a relay address, or the check failed).
    pub fn wrong(&mut self) -> Strike {
        self.checked = None;
        self.fails += 1;
        if self.fails >= RELAY_TRIES {
            *self = Self::default();
            Strike::SwitchOff
        } else {
            Strike::TryAgain
        }
    }

    /// The home found a relay at `relay`.
    pub fn passed(&mut self, relay: &str) {
        self.fails = 0;
        self.checked = Some(relay.trim().to_string());
    }

    /// The entry changed: an address that is not the checked one is no
    /// longer confirmed.
    pub fn edited(&mut self, text: &str) {
        if self.checked.as_deref() != Some(text.trim()) {
            self.checked = None;
        }
    }

    /// The check mark may be pressed only for the address that passed.
    pub fn can_turn_on(&self, text: &str) -> bool {
        !text.trim().is_empty() && self.checked.as_deref() == Some(text.trim())
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Phones {
    pub devices: Vec<Device>,
    pub paired: Vec<Paired>,
    /// "Only paired phones".
    pub strict: bool,
    /// `None` when the image has no remote access.
    pub remote: Option<Remote>,
}

impl Phones {
    pub fn from_state(w: &Value) -> Self {
        let devices = w["phone"]["devices"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|d| d["pairing"].is_null())
                    .filter_map(|d| {
                        Some(Device {
                            id: s(&d["id"])?,
                            name: s(&d["name"]).unwrap_or_default(),
                            os: s(&d["os"]).unwrap_or_default(),
                            kind: s(&d["kind"]).unwrap_or_else(|| "phone".into()),
                            last_seen: s(&d["last_seen"]),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let paired = w["pairing"]["devices"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|d| !d["revoked"].as_bool().unwrap_or(false))
                    .filter_map(|d| {
                        Some(Paired {
                            serial: s(&d["serial"])?,
                            name: s(&d["name"]).unwrap_or_default(),
                            model: s(&d["model"]).unwrap_or_default(),
                            remote: d["remote"].as_bool().unwrap_or(false),
                            added: s(&d["added"]).filter(|a| !a.is_empty()),
                            connected: d["connected"].as_bool().unwrap_or(false),
                            last_seen: s(&d["last_seen"]),
                            pair_again: s(&d["pair_again"]),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Phones {
            devices,
            paired,
            strict: w["pairing"]["strict"].as_bool().unwrap_or(false),
            remote: has(w, "tunnel").then(|| Remote {
                on: w["tunnel"]["on"].as_bool().unwrap_or(false),
                relay: s(&w["tunnel"]["relay"]).unwrap_or_default(),
                status: s(&w["tunnel"]["status"]).unwrap_or_else(|| "off".into()),
                phones: w["tunnel"]["phones"].as_u64().unwrap_or(0),
            }),
        }
    }
}

/// "Dana's phone · iOS": the name, then the system; `unknown` when alpd
/// knows neither.
pub fn device_line(name: &str, os: &str, unknown: &str) -> String {
    let first = if name.is_empty() { unknown } else { name };
    if os.is_empty() {
        first.to_string()
    } else {
        format!("{first} · {os}")
    }
}

/// The password, recovery code and protection level.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Account {
    /// `none`, `console`, `password` or `strong`; unknown before the
    /// password is chosen.
    pub protection: Option<String>,
    pub archive_open: bool,
    pub recovery_set: bool,
    /// RFC 3339.
    pub recovery_made: Option<String>,
    /// Strong protection with an extra passphrase.
    pub serious: bool,
    pub password_reopen: bool,
    /// Settings an earlier system kept on the archive wait for the
    /// password of then (ADR 0041).
    pub earlier: bool,
    /// alpd's `archive.encrypted` for an open archive: an installed pool
    /// says itself whether its files are locked (owner 2026-11-29).
    pub locked: Option<bool>,
    /// The archive is the installed system's pool (`pool` `made`), not
    /// Live's folder: "encrypt later" does not apply to it.
    pub on_pool: bool,
}

impl Account {
    pub fn from_state(w: &Value) -> Self {
        Account {
            protection: s(&w["lock"]["protection"]),
            archive_open: w["archive"]["state"].as_str() == Some("open"),
            recovery_set: w["archive"]["recovery"].as_str() == Some("set"),
            recovery_made: s(&w["archive"]["recovery_made"]),
            serious: w["archive"]["serious"].as_bool().unwrap_or(false),
            password_reopen: w["archive"]["password_reopen"].as_bool().unwrap_or(true),
            earlier: w["archive"]["earlier_settings"].as_bool().unwrap_or(false),
            locked: w["archive"]["encrypted"].as_bool(),
            on_pool: w["pool"].as_str() == Some("made"),
        }
    }

    /// The archive's files are locked: alpd says so for an open archive;
    /// otherwise the levels encrypted with the ALP password (3 and 4).
    /// Only then is there a recovery code (owner 2026-11-29).
    pub fn encrypted(&self) -> bool {
        self.locked.unwrap_or(matches!(
            self.protection.as_deref(),
            Some("password" | "strong")
        ))
    }

    /// Strong protection: the check also asks for the extra passphrase.
    pub fn strong(&self) -> bool {
        self.protection.as_deref() == Some("strong") || self.serious
    }

    /// Encrypt later is offered for the two unencrypted levels, for
    /// Live's folder only (alpd's `archive/encrypt`).
    pub fn can_encrypt_later(&self) -> bool {
        matches!(self.protection.as_deref(), Some("none" | "console")) && !self.on_pool
    }

    /// The text key for the protection line ("about.protection.*").
    pub fn protection_key(&self) -> String {
        format!(
            "about.protection.{}",
            self.protection.as_deref().unwrap_or("none")
        )
    }
}

/// The archive disk in Settings > Disk.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ArchiveDisk {
    /// `none`, `creating`, `open`, `missing`, `failed`.
    pub state: String,
    pub place: Option<String>,
    pub size: u64,
    pub free: u64,
    /// `ok`, `warn` or `bad`.
    pub health: String,
    /// `one_disk`, `mirror` or `all_space` (alpd's `archive.safety`).
    pub safety: Option<String>,
    /// One of its disks is not connected now.
    pub part_gone: bool,
}

impl ArchiveDisk {
    /// The quiet line on Backup Disk about what a broken disk would cost:
    /// text keys for its title and the line under it.
    pub fn safety_keys(&self) -> Option<(&'static str, &'static str)> {
        // Never promise a second copy that is not there (QA U03).
        if self.part_gone {
            return (self.safety.as_deref()? == "mirror")
                .then_some(("disk.safety.two", "disk.safety.two.gone"));
        }
        match self.safety.as_deref()? {
            "one_disk" => Some(("disk.safety.one", "disk.safety.one.d")),
            "mirror" => Some(("disk.safety.two", "disk.safety.two.d")),
            "all_space" => Some(("disk.safety.all", "disk.safety.all.d")),
            _ => None,
        }
    }

    pub fn from_state(w: &Value) -> Self {
        let t = crate::model::home::Tiles::from_state(w);
        let a = &w["archive"];
        ArchiveDisk {
            state: s(&a["state"]).unwrap_or_else(|| "none".into()),
            place: t.place,
            // Without the free room nothing is known of how full it is.
            size: a["size_bytes"]
                .as_u64()
                .filter(|_| a["free_bytes"].is_u64())
                .unwrap_or(0),
            free: a["free_bytes"].as_u64().unwrap_or(0),
            health: t.health,
            // While a second disk is joining, its own lines say how many
            // copies there are (`add_disk_view`).
            safety: s(&a["safety"]["disks"]).filter(|_| a["adding"].is_null()),
            part_gone: !missing_disks(w).is_empty(),
        }
    }

    pub fn used(&self) -> u64 {
        self.size.saturating_sub(self.free)
    }

    /// Percent used, 0 to 100.
    pub fn percent(&self) -> u32 {
        u32::from(crate::model::home::percent(self.used(), self.size))
    }

    /// Without an archive the row offers "Set up".
    pub fn can_resume(&self) -> bool {
        matches!(self.state.as_str(), "none" | "failed")
    }
}

/// The scale choices, like the usual desktop Display settings: from 25% to
/// 300% (owner, 2026-12-27), and anything between as a size of one's own.
pub const SCALE_STEPS: [f64; 12] = [
    0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 2.75, 3.0,
];
/// The narrowest screen the pages are made for, in pixels at 100%: the text
/// can be made larger until the screen has only this much room. Files needs
/// the most: with less, its buttons at the edge leave the screen.
pub const LEAST_WIDTH: f64 = 760.0;
/// The same for its height: 1366 x 768 at 150%.
pub const LEAST_HEIGHT: f64 = 512.0;

/// The largest scale at which a screen of `size` pixels still holds every
/// page, in whole percent; 100% always is.
pub fn most_scale((width, height): (i32, i32)) -> f64 {
    let last = SCALE_STEPS[SCALE_STEPS.len() - 1];
    let room = (f64::from(width) / LEAST_WIDTH).min(f64::from(height) / LEAST_HEIGHT);
    ((room * 100.0).floor() / 100.0).clamp(1.0, last)
}

fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.001
}

/// The list for a screen of `size` pixels: the steps that fit, and the
/// scale `now` in its place when it is none of them.
pub fn scale_list(size: (i32, i32), now: f64) -> Vec<f64> {
    let most = most_scale(size);
    let mut v: Vec<f64> = SCALE_STEPS.iter().copied().filter(|s| *s <= most).collect();
    if !v.iter().any(|s| same(*s, now)) {
        v.push(now);
        v.sort_by(f64::total_cmp);
    }
    v
}

/// Where `now` stands in the list.
pub fn scale_index(list: &[f64], now: f64) -> usize {
    list.iter().position(|s| same(*s, now)).unwrap_or(0)
}

/// What to save for the choice `want`: the automatic one is `null`, so that
/// it stays automatic.
pub fn scale_to_save(want: f64, auto: f64) -> Value {
    if same(want, auto) {
        Value::Null
    } else {
        ((want * 100.0).round() / 100.0).into()
    }
}

/// Small, Normal, Large and Extra large: Normal is what suits this screen
/// (owner, 2026-12-27: 100% on a 4K screen was far too small to be
/// "Normal"), Small a little less, the large ones a quarter and a half more
/// on the nearest step. A small screen has no room for some of them: these
/// are left out.
pub fn text_sizes(auto: f64, most: f64) -> Vec<(&'static str, f64)> {
    let step = |s: f64| ((s * 4.0 - 0.01).round() / 4.0).min(most);
    let small = ((auto * 85.0).round() / 100.0).max(SCALE_STEPS[0]);
    let mut all = vec![
        ("disp.size.small", small),
        ("disp.size.normal", auto),
        ("disp.size.large", step(auto * 1.25)),
        ("disp.size.xl", step(auto * 1.5)),
    ];
    let mut before = 0.0;
    all.retain(|(_, s)| {
        let more = *s > before + 0.001;
        before = f64::max(before, *s);
        more
    });
    all
}

/// Where the size `now` stands among `sizes`.
pub fn size_index(sizes: &[(&str, f64)], now: f64) -> usize {
    let away = |n: usize| (sizes[n].1 - now).abs();
    (0..sizes.len()).fold(0, |best, n| if away(n) < away(best) { n } else { best })
}

/// The lock screen's items the person can hide.
pub const LOCK_ITEMS: [&str; 4] = ["phones", "network", "space", "backup"];
/// The idle lock choices, in seconds ("never" is not offered).
pub const IDLE_CHOICES: [u64; 4] = [60, 300, 900, 1800];

#[derive(Debug, Clone, PartialEq)]
pub struct DisplayPrefs {
    pub scale: Option<f64>,
    /// Seconds until the screen locks by itself.
    pub idle: u64,
    pub lock_hide: Vec<String>,
    /// `None`: this alpd does not offer the switch.
    pub natural_scrolling: Option<bool>,
    pub idle_pref: bool,
    pub lock_hide_pref: bool,
    pub modes: bool,
    pub natural_pref: bool,
    pub auto_scale: Option<f64>,
    /// The dark look (`prefs.ui_dark`: the top bar's switch, Welcome and Settings).
    pub dark: bool,
}

impl DisplayPrefs {
    pub fn from_state(w: &Value) -> Self {
        let p = &w["prefs"];
        DisplayPrefs {
            scale: p["ui_scale"].as_f64(),
            idle: w["console"]["idle_lock_seconds"].as_u64().unwrap_or(300),
            lock_hide: strings(&p["lock_hide"]),
            natural_scrolling: p["natural_scrolling"].as_bool(),
            idle_pref: has(w, "idle_lock_pref"),
            lock_hide_pref: has(w, "lock_hide"),
            modes: has(w, "display_modes"),
            natural_pref: has(w, "natural_scrolling"),
            auto_scale: w["display"]["auto_scale"].as_f64(),
            // Light until the person chooses (ADR 0102).
            dark: p["ui_dark"].as_bool().unwrap_or(false),
        }
    }
}

/// The lock-screen items still shown after switching `item` to `shown`.
pub fn lock_hide_after(current: &[String], item: &str, shown: bool) -> Vec<String> {
    LOCK_ITEMS
        .iter()
        .filter(|x| {
            if **x == item {
                !shown
            } else {
                current.iter().any(|c| c == **x)
            }
        })
        .map(|x| x.to_string())
        // What only a newer service knows stays as it is.
        .chain(
            current
                .iter()
                .filter(|c| *c != item && !LOCK_ITEMS.contains(&c.as_str()))
                .cloned(),
        )
        .collect()
}

/// One screen resolution (`display/modes`).
#[derive(Debug, Clone, PartialEq)]
pub struct Mode {
    pub id: u64,
    pub width: u64,
    pub height: u64,
    pub refresh: Option<f64>,
    pub current: bool,
    pub native: bool,
}

impl Mode {
    /// "1920 × 1080": no refresh rate, so it fits the row (UX gate 0.2.87).
    pub fn text(&self) -> String {
        format!("{} × {}", self.width, self.height)
    }
}

/// One entry per size (the same size at other refresh rates is left out):
/// the current one, else the recommended one, else the first listed.
pub fn distinct(modes: Vec<Mode>) -> Vec<Mode> {
    let rank = |m: &Mode| (!m.current, !m.native);
    let mut out: Vec<Mode> = Vec::new();
    for m in modes {
        match out
            .iter_mut()
            .find(|o| (o.width, o.height) == (m.width, m.height))
        {
            Some(o) if rank(&m) < rank(o) => *o = m,
            Some(_) => {}
            None => out.push(m),
        }
    }
    out
}

pub fn modes(v: &Value) -> Vec<Mode> {
    v["modes"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|m| {
                    Some(Mode {
                        id: m["id"].as_u64()?,
                        width: m["width"].as_u64()?,
                        height: m["height"].as_u64()?,
                        refresh: m["refresh"].as_f64(),
                        current: m["current"].as_bool().unwrap_or(false),
                        native: m["native"].as_bool().unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Seconds to wait before a new resolution goes back by itself (5 to 30).
pub fn revert_in(answer: &Value) -> u64 {
    answer["revert_in"].as_u64().unwrap_or(15).clamp(5, 30)
}

/// The family chain: `member`, or anything else (none).
pub fn chain_member(w: &Value) -> bool {
    w["chain"]["state"].as_str() == Some("member")
}

/// The home notices that only inform and can be closed with an X (alpd's
/// `HOME_NOTES`); a problem's notice always stays.
pub fn note_hideable(step: &str) -> bool {
    step == "phone"
}

/// `prefs.home_hide` after closing `step`'s notice (alpd keeps it).
pub fn home_hide_after(current: &[String], step: &str) -> Vec<String> {
    let mut next: Vec<String> = current
        .iter()
        .filter(|c| note_hideable(c))
        .cloned()
        .collect();
    if note_hideable(step) && !next.iter().any(|c| c == step) {
        next.push(step.to_string());
    }
    next
}

/// `prefs.home_hide` from the state.
pub fn home_hidden(w: &Value) -> Vec<String> {
    w["prefs"]["home_hide"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// A skipped or open setup step that shows on home ("Do it now").
/// `(step, text key)`, in the order of setup; information notices the
/// person closed are left out.
pub fn reminders(w: &Value) -> Vec<(&'static str, &'static str)> {
    let hidden = home_hidden(w);
    let mut r = all_reminders(w);
    r.retain(|(s, _)| !(note_hideable(s) && hidden.iter().any(|h| h == s)));
    r
}

fn all_reminders(w: &Value) -> Vec<(&'static str, &'static str)> {
    let mut r = Vec::new();
    let a = &w["archive"]["state"];
    let a = a.as_str().unwrap_or("none");
    if !w["network"]["online"].as_bool().unwrap_or(false) {
        r.push(("network", "rem.network"));
    }
    if w["lock"]["state"].as_str() == Some("setup") {
        r.push(("password", "rem.password"));
    }
    if matches!(a, "none" | "failed") {
        r.push(("where", "rem.where"));
    }
    let open = a == "open";
    let ph = &w["phone"];
    if open && !ph["paired"].as_bool().unwrap_or(false) && ph["server_url"].is_null() {
        r.push(("phone", "rem.phone"));
    }
    let acc = Account::from_state(w);
    // Every encrypted archive without its words (not only "strong"): a
    // power cut between preparing an installed archive and typing the
    // words back leaves none (review should-fix 5). Never hideable.
    if open && acc.encrypted() && !acc.recovery_set {
        r.push(("recovery", "rem.recovery"));
    }
    if open && acc.protection.as_deref() == Some("password") && !acc.password_reopen {
        r.push(("pwreopen", "rem.pwreopen"));
    }
    if open && acc.earlier {
        r.push(("earlier", "rem.earlier"));
    }
    r
}

// ---------------------------------------------------------------- disks

/// One partition of a disk.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub partuuid: String,
    pub label: String,
    pub name: String,
    pub fs: String,
    pub size_bytes: u64,
}

/// One disk in Advanced > Disks.
#[derive(Debug, Clone, PartialEq)]
pub struct DiskItem {
    pub id: String,
    pub name: String,
    pub model: String,
    pub size_bytes: u64,
    /// `stick`, `internal` or `external`.
    pub kind: String,
    /// `system`, `backup` or `other`.
    pub role: String,
    pub parts: Vec<Part>,
    pub health: Option<String>,
    /// The legend level of its health (`action`, `now`, `critical`).
    pub level: Option<String>,
    pub temperature_c: Option<f64>,
    pub safe_to_remove: bool,
    /// It holds an ALP-OS archive: "Destroy archive", not "Delete".
    pub alp_archive: bool,
    /// The computer's own system on it: `windows` or `macos`.
    pub os: Option<String>,
    /// Hours, damaged areas, connection and room (ADR 0059).
    pub facts: crate::diskfacts::Facts,
    /// Why it cannot be changed (`stick`, `internal_live`, `backup`,
    /// `archive_locked`, `archive_closed`, `write_protected`, `open`).
    pub lock: Option<String>,
}

impl DiskItem {
    /// The computer's own disk: listed, never chosen.
    /// Only an older alpd still says a computer's own disk is "offline"
    /// (`internal_live`); since 0.2.89 it is a disk like any other, with
    /// its state and actions (owner 2026-12-12).
    pub fn offline(&self) -> bool {
        self.lock.as_deref() == Some("internal_live")
    }

    /// The name to show: the model, else the kernel name.
    pub fn title(&self) -> String {
        if !self.model.is_empty() && self.model != self.name {
            self.model.clone()
        } else if !self.name.is_empty() {
            self.name.clone()
        } else {
            self.id.clone()
        }
    }

    /// Only an unlocked external disk with an id can be formatted.
    pub fn can_format(&self) -> bool {
        // A computer's own disk too (owner 2026-12-12); alpd warns about
        // Windows or macOS on it and never formats the system's disk.
        self.lock.is_none() && self.kind != "stick" && !self.id.is_empty()
    }

    /// The partition ids the format call must name (exactly what was shown).
    pub fn part_ids(&self) -> Vec<String> {
        self.parts.iter().map(|p| p.partuuid.clone()).collect()
    }

    /// The text key that says why a locked disk is locked.
    pub fn lock_hint_key(&self) -> &'static str {
        match self.lock.as_deref() {
            Some("stick") => "disks.lock.startover",
            // The archive's disk (owner report 0.2.89: it only said
            // "locked"): in use, waiting for the password, or not open.
            Some("backup") => "disks.lock.backup",
            Some("archive_locked") => "disks.lock.archive_locked",
            Some("archive_closed") => "disks.lock.archive_closed",
            Some("write_protected") => "disks.lock.wp",
            Some("open") => "disks.lock.open",
            _ if !self.id.is_empty() => "disks.lock.other",
            _ => "disks.refused.empty",
        }
    }

    /// Eject: an external disk that is not the archive's.
    pub fn can_eject(&self) -> bool {
        self.kind == "external"
            && !matches!(self.lock.as_deref(), Some("stick" | "backup" | "open"))
    }

    /// The partition whose name "Rename" changes: the largest one with a file
    /// system ALP-OS can name, on an external disk that nothing uses.
    pub fn rename_part(&self) -> Option<&Part> {
        (self.kind == "external" && self.lock.is_none())
            .then_some(&self.parts)?
            .iter()
            .filter(|p| !p.partuuid.is_empty() && name_longest(&p.fs).is_some())
            .max_by_key(|p| p.size_bytes)
    }

    /// The label to start with: the first partition's, if it is valid. An
    /// archive's own name is not for a plain disk: `alp-pool` on an emptied
    /// one was taken for the archive (owner, 0.3.65).
    pub fn start_label(&self) -> String {
        self.parts
            .first()
            .map(|p| p.label.clone())
            .filter(|l| label_ok(l) && !self.alp_archive && !l.starts_with("alp-"))
            .unwrap_or_default()
    }
}

/// A disk name for formatting: 1 to 11 of letters, digits, space, `_`, `-`.
pub fn label_ok(l: &str) -> bool {
    (1..=11).contains(&l.chars().count())
        && l.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-'))
}

/// The longest name a file system takes (`alp_live::disks::new_name`).
pub fn name_longest(fs: &str) -> Option<i32> {
    match fs {
        "exfat" | "vfat" => Some(11),
        "ext4" | "ext3" | "ext2" => Some(16),
        "ntfs" => Some(32),
        _ => None,
    }
}

/// Letters, digits, space, `_` and `-`, not first: what a disk's new name
/// may have.
pub fn new_name_ok(name: &str, fs: &str) -> bool {
    let t = name.trim();
    !t.is_empty()
        && !t.starts_with('-')
        && name_longest(fs).is_some_and(|n| t.len() <= n as usize)
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-'))
}

/// `live/disks` as the list: open disks first, the computer's own last.
pub fn disks(v: &Value) -> Vec<DiskItem> {
    let mut list: Vec<DiskItem> = v["disks"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|d| {
                    let kind = s(&d["kind"]).unwrap_or_else(|| "external".into());
                    // An older alpd sends no `lock` for a computer's own
                    // disk: it was never usable there.
                    let lock = match d.get("lock") {
                        Some(l) => s(l),
                        None => (kind == "internal").then(|| "internal_live".into()),
                    };
                    DiskItem {
                        id: s(&d["id"]).unwrap_or_default(),
                        name: s(&d["name"]).unwrap_or_default(),
                        model: s(&d["model"]).unwrap_or_default(),
                        size_bytes: d["size_bytes"].as_u64().unwrap_or(0),
                        kind,
                        role: s(&d["role"]).unwrap_or_else(|| "other".into()),
                        parts: d["parts"]
                            .as_array()
                            .map(|p| {
                                p.iter()
                                    .map(|p| Part {
                                        partuuid: s(&p["partuuid"]).unwrap_or_default(),
                                        label: s(&p["label"]).unwrap_or_default(),
                                        name: s(&p["name"]).unwrap_or_default(),
                                        fs: s(&p["fs"]).unwrap_or_default(),
                                        size_bytes: p["size_bytes"].as_u64().unwrap_or(0),
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                        health: s(&d["health"]),
                        level: s(&d["level"]),
                        temperature_c: d["temperature_c"].as_f64(),
                        safe_to_remove: d["safe_to_remove"].as_bool().unwrap_or(false),
                        alp_archive: d["alp_archive"].as_bool().unwrap_or(false),
                        os: s(&d["os"]),
                        facts: crate::diskfacts::Facts::from_json(d),
                        lock,
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    list.sort_by_key(DiskItem::offline);
    list
}

/// What `disks/format/estimate` says.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Estimate {
    pub size_bytes: u64,
    pub bytes_used: u64,
    pub files: Option<u64>,
    pub confirm: Value,
    pub warnings: Vec<String>,
    pub quick_text: Option<String>,
    pub photos_not_in_archive: u64,
    /// One disk of an old archive of several: the warning says so.
    pub archive_line: Option<String>,
}

pub fn estimate(v: &Value) -> Estimate {
    Estimate {
        size_bytes: v["size_bytes"].as_u64().unwrap_or(0),
        bytes_used: v["bytes_used"].as_u64().unwrap_or(0),
        files: v["files"].as_u64(),
        confirm: v["confirm"].clone(),
        warnings: strings(&v["warnings"]),
        quick_text: s(&v["quick"]["text"]),
        photos_not_in_archive: v["photos_not_in_archive"].as_u64().unwrap_or(0),
        archive_line: crate::delete_wizard::archive_line(&v["archive_share"]),
    }
}

impl Estimate {
    /// The disk holds an operating system (alpd's `system`, `windows` or
    /// `bitlocker` warning): alpd wants `os_erase` with the format.
    pub fn needs_os_confirm(&self) -> bool {
        self.warnings
            .iter()
            .any(|w| matches!(w.as_str(), "system" | "windows" | "bitlocker"))
    }
}

/// The `disks/format` body: the checked partitions, the password
/// and the server's `confirm` token (the label only when given).
pub fn format_body(
    disk: &DiskItem,
    password: &str,
    label: &str,
    fs: &str,
    est: &Estimate,
) -> Value {
    let mut b = serde_json::json!({
        "disk_id": disk.id,
        "partuuids": disk.part_ids(),
        // The only way for a disk that is not the deleted archive's (ADR 0097).
        "mode": "quick",
        "password": password,
        "fs": fs,
        "confirm": est.confirm,
    });
    if !label.is_empty() {
        b["label"] = Value::String(label.to_string());
    }
    // Flow diagram 5: the warnings shown said the disk holds an operating
    // system, so the slide confirmed erasing it.
    if est.needs_os_confirm() {
        b["os_erase"] = Value::Bool(true);
    }
    b
}

/// The format or reset job in the state; `None` when another job is shown.
#[derive(Debug, Clone, PartialEq)]
pub struct JobView {
    pub percent: u64,
    pub message: String,
    pub seconds_left: Option<u64>,
    /// `running`, `done`, `failed`, `cancelled`.
    pub state: String,
    pub error: Option<String>,
}

pub fn job(w: &Value, id: &str) -> Option<JobView> {
    let j = &w["archive"]["job"];
    if j["id"].as_str() != Some(id) {
        return None;
    }
    Some(JobView {
        percent: j["percent"].as_u64().unwrap_or(0).min(100),
        message: s(&j["message"]).unwrap_or_default(),
        seconds_left: j["seconds_left"].as_u64(),
        state: s(&j["state"]).unwrap_or_default(),
        error: s(&j["error"]["message"]),
    })
}

/// "Delete everything" still runs: it erases, or waits for the restart
/// that follows it (alpd keeps the job `running` until then). Its page then
/// stays in front of the setup and sign-in pages, which would otherwise
/// start on this screen's old state (owner's 0.2.89 report).
pub fn reset_running(w: &Value) -> bool {
    job(w, "reset").is_some_and(|j| matches!(j.state.as_str(), "running" | "cancelling"))
}

/// What the screen does while a reset runs.
#[derive(Debug, PartialEq)]
pub struct ResetShow {
    /// alpd signed the console out as it took the reset.
    pub lock: bool,
    /// This screen has no page for it yet.
    pub build: bool,
}

/// `None`: no reset runs. The page follows alpd's job, not the answer to the
/// request: a state that says "locked" often comes before that answer, and
/// hours of writing then ran behind the lock page and Home (VM test, 0.3.7).
pub fn reset_show(w: &Value, open: bool, built: bool) -> Option<ResetShow> {
    reset_running(w).then(|| ResetShow {
        lock: open && !crate::model::Screen::from_state(w).open,
        build: !built,
    })
}

/// One block of the partition bar: `role` is `backup`, `system`, `other` or
/// `free`; `part` points into the disk's partitions.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub role: &'static str,
    pub weight: u64,
    pub part: Option<usize>,
}

/// The blocks of the partition bar, by size (0.2.7 `partBar`).
pub fn segments(d: &DiskItem) -> Vec<Segment> {
    let used: u64 = d.parts.iter().map(|p| p.size_bytes).sum();
    let size = d.size_bytes.max(used).max(1);
    let role = match d.role.as_str() {
        "backup" => "backup",
        "system" => "system",
        _ => "other",
    };
    let n = d.parts.len().max(1) as u64;
    let mut v: Vec<Segment> = d
        .parts
        .iter()
        .enumerate()
        .map(|(i, p)| Segment {
            role,
            weight: if p.size_bytes > 0 {
                p.size_bytes
            } else {
                size / n
            },
            part: Some(i),
        })
        .collect();
    if used > 0 && size - used > size / 100 {
        v.push(Segment {
            role: "free",
            weight: size - used,
            part: None,
        });
    }
    if v.is_empty() {
        v.push(Segment {
            role: "free",
            weight: size,
            part: None,
        });
    }
    v
}

// ---------------------------------------------------------------- files

/// A file or folder listed on another disk.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Listing {
    pub entries: Vec<Entry>,
    pub truncated: bool,
    pub skipped: u64,
}

pub fn listing(v: &Value) -> Listing {
    Listing {
        entries: v["entries"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|e| {
                        Some(Entry {
                            name: s(&e["name"])?,
                            dir: e["dir"].as_bool().unwrap_or(false),
                            size_bytes: e["size_bytes"].as_u64(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        truncated: v["truncated"].as_bool().unwrap_or(false),
        skipped: v["skipped"].as_u64().unwrap_or(0),
    }
}

/// A disk or stick in the Files view (`state.media`).
#[derive(Debug, Clone, PartialEq)]
pub struct Media {
    pub id: String,
    pub label: Option<String>,
    pub fs_type: Option<String>,
    pub size_bytes: Option<u64>,
    /// Why alpd will not open it (shown as text).
    pub refused: Option<String>,
}

pub fn media(w: &Value) -> Vec<Media> {
    w["media"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|m| {
                    Some(Media {
                        id: s(&m["id"])?,
                        label: s(&m["label"]).filter(|l| !l.is_empty()),
                        fs_type: s(&m["fs_type"]),
                        size_bytes: m["size_bytes"].as_u64(),
                        refused: s(&m["refused"]).filter(|r| !r.is_empty()),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// What a file name can be previewed as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Image,
    Video,
    Text,
    Other,
}

pub fn kind_of(name: &str) -> Kind {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "jpe" | "jfif" | "png" | "gif" | "webp" | "bmp" => Kind::Image,
        "mp4" | "m4v" | "insv" | "mov" | "webm" => Kind::Video,
        "txt" | "log" | "md" | "csv" | "json" | "xml" | "ini" | "cfg" | "conf" | "nfo" => {
            Kind::Text
        }
        _ => Kind::Other,
    }
}

/// `850 B`, `12 KB`, `3.4 MB`, `1 GB` for a file size.
pub fn file_size(b: u64) -> String {
    if b < 1_000 {
        format!("{b} B")
    } else if b < 1_000_000 {
        format!("{} KB", (b as f64 / 1e3).round() as u64)
    } else if b < 1_000_000_000 {
        format!("{:.1} MB", b as f64 / 1e6)
    } else {
        crate::model::home::size(b)
    }
}

/// The Terminal frame is allowed only on its own local port.
pub fn terminal_url_ok(url: &str) -> bool {
    url.strip_prefix("http://127.0.0.1:8413/")
        .is_some_and(|rest| !rest.contains(['@', '\\', ' ']))
}

// ------------------------------------------------------- the (i) messages

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Lv {
    Info,
    Warn,
    Bad,
}

/// One message in the list behind the (i).
#[derive(Debug, Clone, PartialEq)]
pub struct Msg {
    pub id: String,
    /// Seconds since 1970.
    pub time: u64,
    pub level: Lv,
    pub text: String,
    pub code: Option<String>,
    pub key: Option<String>,
    pub step: Option<String>,
    pub detail: Option<String>,
    pub resolved: bool,
}

impl Msg {
    /// The warning about replaced recovery words: nobody can close it.
    pub fn stays(&self) -> bool {
        self.key.as_deref() == Some("recovery.replace")
    }

    pub fn new(id: &str, level: Lv, text: &str) -> Self {
        Msg {
            id: id.to_string(),
            time: 0,
            level,
            text: text.to_string(),
            code: None,
            key: None,
            step: None,
            detail: None,
            resolved: false,
        }
    }
}

/// The messages: what the state says (an entry that goes away is marked
/// resolved), what this screen saw (a failed action) and alpd's own events.
#[derive(Debug, Default)]
pub struct ErrLog {
    pub list: Vec<Msg>,
    seen: u64,
    seq: u64,
    cleared: u64,
    dismissed: Vec<String>,
}

/// Messages kept at most.
const MOST: usize = 200;

impl ErrLog {
    /// Adds a message (or renews the one with the same id); returns whether
    /// anything changed.
    pub fn add(&mut self, mut m: Msg, now: u64) -> bool {
        if m.id.is_empty() {
            self.seq += 1;
            m.id = format!("c{}", self.seq);
        }
        m.time = if m.time == 0 { now } else { m.time };
        if let Some(i) = self.list.iter().position(|e| e.id == m.id) {
            let old = &mut self.list[i];
            if old.resolved || old.text != m.text {
                // It is new again: on top, like every new one.
                self.list.remove(i);
                self.list.insert(0, m);
                return true;
            }
            // The same message with other details: they are shown as they
            // are now, and the message is as old as it was.
            m.time = old.time;
            if *old != m {
                *old = m;
                return true;
            }
            return false;
        }
        if self.list.len() >= MOST {
            // The oldest that is over goes; an event older than all of
            // them does not come in (it would push out the next one, at
            // every read).
            let over = |e: &Msg| e.resolved || !e.id.starts_with("st:");
            let old = (0..self.list.len())
                .filter(|&i| over(&self.list[i]))
                .min_by_key(|&i| self.list[i].time);
            match old {
                Some(i) if self.list[i].time <= m.time || !over(&m) => {
                    self.list.remove(i);
                }
                Some(_) => return false,
                None => {
                    self.list.pop();
                }
            }
        }
        self.list.insert(0, m);
        true
    }

    pub fn resolve(&mut self, id: &str) -> bool {
        match self.list.iter_mut().find(|e| e.id == id && !e.resolved) {
            Some(e) => {
                e.resolved = true;
                true
            }
            None => false,
        }
    }

    /// Reads the state's problems; `t` gives the text of a key. Returns
    /// whether the list changed.
    pub fn sync(&mut self, w: &Value, now: u64, t: &dyn Fn(&str) -> String) -> bool {
        let mut changed = false;
        let mut present: Vec<String> = Vec::new();
        let mut put = |log: &mut ErrLog, m: Msg| -> bool {
            present.push(m.id.clone());
            log.add(m, now)
        };
        for (level, key) in warnings(w) {
            changed |= put(self, Msg::new(&format!("st:{key}"), level, &t(key)));
        }
        let err = |e: &Value| s(&e["message"]).or_else(|| s(&e["key"]));
        let a = &w["archive"]["error"];
        if let Some(detail) = err(a) {
            let mut m = Msg::new("st:arch.error", Lv::Bad, &t("about.err.archive"));
            m.code = s(&a["code"]);
            m.key = s(&a["key"]);
            // Where to go, when the broken disk can be replaced.
            m.detail = Some(
                if crate::awaiting::REPLACE_DISK && w["archive"]["replaces"].is_string() {
                    format!("{detail} {}", t("replace.alert"))
                } else {
                    detail
                },
            );
            m.step = s(&w["archive"]["job"]["step"]);
            changed |= put(self, m);
        }
        let g = &w["immich"]["error"];
        if let Some(detail) = err(g) {
            let mut m = Msg::new("st:immich.error", Lv::Bad, &t("about.err.gallery"));
            m.code = s(&g["code"]);
            m.key = s(&g["key"]);
            m.detail = Some(detail);
            changed |= put(self, m);
        }
        for c in w["hardware"]["checks"].as_array().into_iter().flatten() {
            if c["status"].as_str() == Some("fail") {
                let item = s(&c["item"]).or_else(|| s(&c["id"])).unwrap_or_default();
                let id = format!("st:hw:{item}");
                let mut m = Msg::new(
                    &id,
                    Lv::Bad,
                    &format!("{item}: {}", s(&c["value"]).unwrap_or_default()),
                );
                m.code = s(&c["code"]);
                m.detail = s(&c["advice"]);
                changed |= put(self, m);
            }
        }
        // alpd's events (`alp_live::events`): the ones the owner must see.
        for e in w["events"].as_array().into_iter().flatten() {
            // How the file manager left the disks, for who left its page.
            if e["kind"] == "file_manager" {
                let how = e["result"].as_str().and_then(crate::fileman_view::ended_as);
                let (Some((kind, key)), Some(at)) = (how, e["at"].as_u64()) else {
                    continue;
                };
                let level = if kind == "bad" { Lv::Bad } else { Lv::Info };
                let mut m = Msg::new(&format!("sv:{at}:{key}"), level, &t("fileman.title"));
                // The words for more disks are right for one too.
                m.detail = Some(t(&crate::fileman_view::many(key, 2)));
                m.time = at;
                m.key = Some(key.to_string());
                changed |= put(self, m);
                continue;
            }
            let key = match (e["kind"].as_str(), e["result"].as_str()) {
                (Some("recovery.replace"), Some("done")) => "recovery.replace",
                (Some("password.change"), Some("done")) => "password.change",
                (Some("encryption.on"), Some("done")) => "encryption.on",
                (Some("admin_shell"), Some("started")) => "admin_shell.open",
                // A failed one is the archive's own alert (ALP-STO-127).
                (Some("pool.check"), Some("done")) => "pool.check",
                _ => continue,
            };
            let Some(at) = e["at"].as_u64() else { continue };
            let id = format!("sv:{at}:{key}");
            let mut m = match crate::msgkind::event_text_keys(key) {
                Some((title, text)) => {
                    let mut m = Msg::new(&id, Lv::Info, &t(title));
                    m.detail = Some(t(text));
                    m
                }
                None => Msg::new(&id, Lv::Info, &t(&format!("ev.{key}"))),
            };
            m.time = at;
            m.key = Some(key.to_string());
            changed |= put(self, m);
        }
        let gone: Vec<String> = self
            .list
            .iter()
            .filter(|e| {
                (e.id.starts_with("st:") || e.id.starts_with("sv:")) && !present.contains(&e.id)
            })
            .map(|e| e.id.clone())
            .collect();
        for id in gone {
            changed |= self.resolve(&id);
        }
        changed
    }

    /// The dot's colour: worst open message not yet seen.
    pub fn tone(&self) -> Option<Lv> {
        self.list
            .iter()
            .filter(|e| !e.resolved && e.time > self.seen && e.level != Lv::Info)
            .map(|e| e.level)
            .max()
    }

    /// The dot by message kind (0.2.88): the most serious unread kind.
    pub fn kind_dot(&self) -> Option<crate::msgkind::Kind> {
        crate::msgkind::dot(&self.list, self.seen)
    }

    pub fn mark_seen(&mut self, now: u64) {
        self.seen = now;
    }

    /// Sets the cleared time. Does not modify the message list.
    pub fn clear(&mut self, now: u64) {
        self.cleared = now;
    }

    /// Returns the messages that should be shown in the window, in list order.
    /// Includes messages whose time is after the last clear, and also
    /// unresolved messages of kind Approve, and Change messages that have not
    /// been dismissed.
    pub fn window_rows(&self) -> Vec<&Msg> {
        let mut res = Vec::new();
        for e in &self.list {
            if e.time > self.cleared {
                res.push(e);
                continue;
            }
            use crate::msgkind::{Kind, kind_of};
            let k = kind_of(e);
            if !e.resolved && k == Kind::Approve {
                res.push(e);
                continue;
            }
            if k == Kind::Change && self.still_told(e) {
                res.push(e);
            }
        }
        res
    }

    /// [`Self::window_rows`], owned.
    pub fn shown(&self) -> Vec<Msg> {
        self.window_rows().into_iter().cloned().collect()
    }

    /// The clear time alpd kept from before this screen started. A time ahead
    /// of the clock is not taken, and one from here (Clear while the clock was
    /// ahead) is brought back to it: it would hide new messages. Returns
    /// whether anything changed.
    pub fn clear_kept(&mut self, kept: u64, now: u64) -> bool {
        let before = self.cleared;
        self.cleared = before.min(now);
        if kept <= now {
            self.cleared = self.cleared.max(kept);
        }
        self.cleared != before
    }

    /// A Change message shows until it is closed. The one about replaced
    /// recovery words cannot be closed: it goes when alpd stops telling it,
    /// after 14 days (owner, 2026-12-23).
    fn still_told(&self, e: &Msg) -> bool {
        if e.stays() {
            !e.resolved
        } else {
            !self.dismissed.contains(&e.id)
        }
    }

    /// Marks a message as dismissed if it exists and is not already dismissed.
    /// Returns whether the dismissed list changed.
    pub fn dismiss(&mut self, id: &str) -> bool {
        if self.dismissed.contains(&id.to_string()) {
            return false;
        }
        if self.list.iter().any(|e| e.id == id && !e.stays()) {
            self.dismissed.push(id.to_string());
            true
        } else {
            false
        }
    }

    /// Returns all Change kind messages that have not been dismissed, in list order.
    pub fn lock_alerts(&self) -> Vec<&Msg> {
        let mut res = Vec::new();
        use crate::msgkind::{Kind, kind_of};
        for e in &self.list {
            let k = kind_of(e);
            if k == Kind::Change && self.still_told(e) {
                res.push(e);
            }
        }
        res
    }
}

/// The message "This computer is too hot" ([`warnings`]).
pub const HOT_ID: &str = "st:status.bad.hot";

/// The problems the state itself reports, as the web console listed them.
pub fn warnings(w: &Value) -> Vec<(Lv, &'static str)> {
    let a = &w["archive"];
    let mut out = Vec::new();
    if w["system"]["too_hot"] == true {
        out.push((Lv::Bad, "status.bad.hot"));
    }
    if a["state"].as_str() == Some("missing") {
        out.push((Lv::Bad, "status.bad.archive"));
        return out;
    }
    if !w["network"]["online"].as_bool().unwrap_or(false) {
        out.push((Lv::Warn, "status.warn.network"));
    }
    let space = [
        a["space"].as_str().unwrap_or("ok"),
        w["index"]["space"].as_str().unwrap_or("ok"),
    ];
    // `space.full`: uploads stay refused until there is clearly more room.
    if space.contains(&"full")
        || w["immich"]["state"].as_str() == Some("paused")
        || w["immich"]["error"]["key"].as_str() == Some("space.full")
    {
        out.push((Lv::Bad, "status.bad.full"));
    } else if space.contains(&"low") {
        out.push((Lv::Warn, "status.warn.lowspace"));
    }
    if w["immich"]["state"].as_str() == Some("failed") {
        out.push((Lv::Bad, "status.bad.gallery"));
    }
    out
}

/// The disks Start over erases (`archive.disks`: every disk of a pool that
/// ALP-OS prepared, one or a two-disk copy; empty for Live's folder
/// archive). Owner report 0.2.93: Start over refused them; it now makes
/// them plain exFAT disks, after the warning names them.
pub fn reset_erases(w: &Value) -> Vec<String> {
    w["archive"]["disks"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// What `reset/confirm` answered (review S4): the single-use token and
/// the photo disks Start over erases now (`erases`), and those of the pool
/// not connected (`missing`, left as they are). alpd bound the token to
/// exactly these disks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResetLast {
    pub token: String,
    pub erases: Vec<String>,
    pub missing: Vec<String>,
    /// How long a safe delete takes, about; none without a disk to erase.
    pub safe_seconds: Option<u64>,
    /// The archive's own keys are destroyed by a quick delete too.
    pub encrypted: bool,
}

pub fn reset_last(v: &Value) -> ResetLast {
    let names = |k: &str| -> Vec<String> {
        v[k].as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    ResetLast {
        token: v["confirm"].as_str().unwrap_or_default().to_string(),
        erases: names("erases"),
        missing: names("missing"),
        safe_seconds: v["safe_seconds"].as_u64(),
        encrypted: v["encrypted"].as_bool().unwrap_or(false),
    }
}

/// "A", "A and B", "A, B and C".
pub fn list_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// What Start over could also erase (owner decision 2026-12-21: it always
/// resets ALP-OS and its settings, and asks whether to erase the archive).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetArchive {
    /// No archive set up.
    None,
    /// Disks ALP-OS prepared (a pool: one disk, or a two-disk copy).
    Pool,
    /// An encrypted folder archive on a backup disk.
    Folder,
    /// An unprotected folder: its photos stay as normal files either way,
    /// so there is nothing to ask.
    OpenFolder,
}

impl ResetArchive {
    pub fn from_state(w: &Value) -> Self {
        if w["pool"].as_str() == Some("made") || !reset_erases(w).is_empty() {
            return Self::Pool;
        }
        match w["archive"]["state"].as_str().unwrap_or("none") {
            "none" => Self::None,
            _ if crate::model::setup::locked_files(w) => Self::Folder,
            _ => Self::OpenFolder,
        }
    }

    /// Is the person asked whether to erase it too?
    pub fn asks(self) -> bool {
        matches!(self, Self::Pool | Self::Folder)
    }
}

/// The text keys of Start over's pages for the person's answer (pure).
/// `erase`: they chose to erase the archive too (only when asked).
/// Every lose and keep key is filled with `{names}` (the pool's disks) and
/// `{name}` (the backup disk); keys without them ignore both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResetTexts {
    pub title: &'static str,
    pub lead: &'static str,
    pub lose: Vec<&'static str>,
    pub keep: Vec<&'static str>,
    pub lead2: &'static str,
    pub warn2: &'static str,
    pub lead3: &'static str,
    pub slide: &'static str,
    pub working: &'static str,
    pub run_title: &'static str,
    pub ok: &'static str,
}

pub fn reset_texts(kind: ResetArchive, locked: bool, erase: bool) -> ResetTexts {
    let erase = erase && kind.asks();
    let pick = |a: &'static str, b: &'static str| if erase { a } else { b };
    let mut lose = Vec::new();
    let mut keep = Vec::new();
    match (kind, erase) {
        (ResetArchive::Pool, true) => lose.push(if locked {
            "reset.lose.pool"
        } else {
            "reset.lose.pool.open"
        }),
        (ResetArchive::Folder, true) => lose.push("reset.lose.archive"),
        (ResetArchive::Pool, false) => keep.push("reset.keep.pool"),
        (ResetArchive::Folder, false) => keep.push("reset.keep.archive"),
        (ResetArchive::OpenFolder, _) => keep.push("reset.keep.archive.open"),
        (ResetArchive::None, _) => {}
    }
    lose.push("reset.lose.index");
    // Nothing of erased photo disks stays.
    if !(erase && kind == ResetArchive::Pool) {
        keep.push("reset.keep.disk");
    }
    keep.extend(["reset.keep.computer", "reset.keep.phones"]);
    let warn2 = match (kind, erase, locked) {
        (_, true, true) => "reset.2.warn",
        (ResetArchive::Pool, true, false) => "reset.2.warn.pool.open",
        (_, true, false) => "reset.2.warn.open",
        // Kept: what opens it again (the stick's key is erased).
        (ResetArchive::Pool, false, true) => "reset.need.words",
        (ResetArchive::Pool, false, false) => "reset.need.pool.open",
        (ResetArchive::Folder, false, _) => "reset.need.folder",
        _ => "reset.2.warn.settings",
    };
    ResetTexts {
        title: pick("reset.1.title", "reset.1.title.keep"),
        lead: pick("reset.1.lead", "reset.1.lead.keep"),
        lose,
        keep,
        lead2: pick("reset.2.lead", "reset.2.lead.keep"),
        warn2,
        lead3: pick("reset.3.lead", "reset.3.lead.keep"),
        slide: pick("reset.slide", "reset.slide.keep"),
        working: pick("reset.working", "reset.working.keep"),
        run_title: pick("reset.run.title", "reset.run.title.keep"),
        ok: pick("reset.ok", "reset.ok.keep"),
    }
}

/// The archive's disks that are not connected now (`archive.missing_disks`,
/// names as the user saw them in the installer), for `{name}` in
/// `needs.disk.named`.
pub fn missing_disks(w: &Value) -> String {
    w["archive"]["missing_disks"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

/// What needs the person, for the top of the messages: `(text key, button
/// key, action)` where the action is `disk`, `recovery` or a reminder step.
pub fn needs_you(w: &Value) -> Vec<(&'static str, &'static str, String)> {
    let mut out = Vec::new();
    let acc = Account::from_state(w);
    if w["archive"]["state"].as_str() == Some("missing") {
        // Name the disk when alpd knows which one is not connected (the
        // installed system's pool; field report 0.2.89).
        let key = if missing_disks(w).is_empty() {
            "needs.disk"
        } else {
            "needs.disk.named"
        };
        out.push((key, "needs.disk.do", "disk".to_string()));
    }
    if acc.archive_open && acc.encrypted() && !acc.recovery_set {
        out.push((
            "needs.recovery",
            "needs.recovery.do",
            "recovery".to_string(),
        ));
    }
    for (step, key) in reminders(w) {
        if step != "recovery" {
            out.push((key, "home.rem.do", step.to_string()));
        }
    }
    out
}

// ------------------------------------------------------- the screen saver

/// What this screen remembers by itself (alpd keeps no such setting):
/// the photo frame on or off, and the live activity graphs on the lock
/// screen (off by default: an advanced view, UX review 0.2.86, P1 daily 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LocalPrefs {
    pub saver: bool,
    pub activity: bool,
}

impl LocalPrefs {
    pub fn parse(text: &str) -> Self {
        let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        LocalPrefs {
            saver: v["saver"].as_bool().unwrap_or(false),
            activity: v["activity"].as_bool().unwrap_or(false),
        }
    }

    pub fn to_text(self) -> String {
        serde_json::json!({ "saver": self.saver, "activity": self.activity }).to_string()
    }

    pub fn load(path: &std::path::Path) -> Self {
        use std::io::Read;
        let mut t = String::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(4097).read_to_string(&mut t))
            .ok()
            .filter(|n| *n <= 4096)
            .map(|_| t)
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    /// Best effort: a screen that cannot write keeps the choice until it
    /// restarts.
    pub fn save(self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        // Beside it first: a power cut must not leave half a file, which
        // reads as "everything off".
        let new = path.with_extension("new");
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&new)?;
            f.write_all(self.to_text().as_bytes())?;
            f.sync_all()?;
        }
        std::fs::rename(&new, path)
    }
}

/// Where the photo frame choice is kept.
pub fn prefs_path() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".local/state")))
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
    base.join("alp-screen").join("prefs.json")
}

/// Ctrl+Alt+Shift+T and no other modifier (ADR 0043). `letter` is the
/// key's lower-case character; `keycode` (XKB, the T key's place: 28) also
/// counts, so the shortcut works on a right-to-left or Cyrillic layout too.
pub fn admin_shell_keys(
    letter: Option<char>,
    keycode: u32,
    ctrl: bool,
    alt: bool,
    shift: bool,
    other: bool,
) -> bool {
    ctrl && alt && shift && !other && (letter == Some('t') || keycode == 28)
}

/// Ctrl+Alt+F2 and no other modifier but Shift (ADR 0047): the
/// maintenance login on tty2. With Ctrl and Alt held the keymap names the
/// key `XF86Switch_VT_2`, otherwise `F2`; `keycode` (XKB, the F2 key's
/// place: 68) also counts.
pub fn maintenance_login_keys(
    name: Option<&str>,
    keycode: u32,
    ctrl: bool,
    alt: bool,
    other: bool,
) -> bool {
    ctrl && alt && !other && (matches!(name, Some("F2" | "XF86Switch_VT_2")) || keycode == 68)
}

/// `D•••'s iPhone` style shortening is the lock screen's; here only the
/// seconds a person has been idle decide the saver.
pub fn idle_over(idle_seconds: u64, since_last_touch: u64, in_gallery: bool) -> bool {
    let limit = if in_gallery {
        idle_seconds.max(30 * 60)
    } else {
        idle_seconds
    };
    since_last_touch >= limit
}

#[cfg(test)]
mod tests {
    #[test]
    fn larger_text_stays_on_the_screen() {
        let most = |w, h| *scale_list((w, h), 1.0).last().unwrap();
        assert_eq!((most(640, 480), most(1024, 600)), (1.0, 1.0));
        assert_eq!((most(1280, 800), most(1366, 768)), (1.5, 1.5));
        assert_eq!((most(1920, 1080), most(3840, 2160)), (2.0, 3.0));
        // Very wide: the height has the last word.
        assert_eq!(most_scale((2560, 1080)), 2.1);
    }

    #[test]
    fn refused_photos_are_told_while_the_gallery_goes_on() {
        let full = |immich| {
            warnings(&json!({"archive": {"state": "open", "space": "low"}, "immich": immich}))
                .iter()
                .any(|(_, k)| *k == "status.bad.full")
        };
        assert!(full(
            json!({"state": "ready", "error": {"key": "space.full"}})
        ));
        assert!(!full(json!({"state": "ready", "error": null})));
    }

    #[test]
    fn two_copies_are_not_promised_while_a_disk_is_gone() {
        let mut w = json!({"archive": {"state": "open", "missing_disks": [],
            "safety": {"disks": "mirror"}, "adding": null}});
        let keys = |w: &Value| ArchiveDisk::from_state(w).safety_keys().map(|k| k.1);
        assert_eq!(keys(&w), Some("disk.safety.two.d"));
        w["archive"]["missing_disks"] = json!(["WDC"]);
        assert_eq!(keys(&w), Some("disk.safety.two.gone"));
        w["archive"]["safety"]["disks"] = json!("all_space");
        assert_eq!(keys(&w), None);
    }

    #[test]
    fn too_hot_is_a_message_until_it_is_over() {
        let mut log = ErrLog::default();
        let t = |k: &str| k.to_string();
        let hot = |on: bool| json!({"network": {"online": true}, "system": {"too_hot": on}});
        assert!(log.sync(&hot(true), 100, &t));
        let m = log.list.iter().find(|m| m.id == HOT_ID).unwrap();
        assert!(!m.resolved && m.level == Lv::Bad);
        assert!(log.sync(&hot(false), 130, &t));
        assert!(log.list.iter().find(|m| m.id == HOT_ID).unwrap().resolved);
    }

    #[test]
    fn the_reset_page_stays_until_the_restart() {
        let w = |state: &str, step: &str| {
            serde_json::json!({"lock": {"state": "setup"},
                "archive": {"job": {"id": "reset", "state": state, "step": step}}})
        };
        assert!(super::reset_running(&w("running", "erasing")));
        assert!(super::reset_running(&w("running", "restarting")));
        assert!(!super::reset_running(&w("failed", "erasing")));
        assert!(!super::reset_running(&w("done", "restarting")));
        let other =
            serde_json::json!({"archive": {"job": {"id": "archive.create", "state": "running"}}});
        assert!(!super::reset_running(&other));
    }

    #[test]
    fn a_running_reset_is_shown_also_behind_the_lock() {
        let w = |state: &str, console: &str| {
            json!({"lock": {"state": "open"}, "console": {"state": console},
                "archive": {"job": {"id": "reset", "state": state, "step": "overwriting"}}})
        };
        let show = |lock, build| Some(ResetShow { lock, build });
        // "Locked" before the answer to the request: lock, and show it.
        let run = w("running", "locked");
        assert_eq!(reset_show(&run, true, false), show(true, true));
        // Already locked, with and without a page.
        assert_eq!(reset_show(&run, false, false), show(false, true));
        assert_eq!(reset_show(&run, false, true), show(false, false));
        // Signed in again while it runs.
        assert_eq!(
            reset_show(&w("running", "open"), true, true),
            show(false, false)
        );
        for end in ["failed", "done"] {
            assert_eq!(reset_show(&w(end, "locked"), false, true), None);
        }
    }

    #[test]
    fn the_reset_page_says_do_not_switch_off() {
        let t =
            crate::i18n::Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        for k in ["reset.run.sub", "reset.run.safe", "reset.run.safe.left"] {
            assert!(t.t(k).contains("Do not switch off"), "{k}");
        }
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn the_maintenance_shortcut_needs_all_four_keys() {
        let t = Some('t');
        assert!(admin_shell_keys(t, 28, true, true, true, false));
        // Another layout: the same key, another letter.
        assert!(admin_shell_keys(
            Some('\u{5d0}'),
            28,
            true,
            true,
            true,
            false
        ));
        assert!(!admin_shell_keys(t, 28, true, true, false, false));
        assert!(!admin_shell_keys(t, 28, true, false, true, false));
        assert!(!admin_shell_keys(t, 28, false, true, true, false));
        assert!(!admin_shell_keys(t, 28, true, true, true, true));
        assert!(!admin_shell_keys(Some('r'), 27, true, true, true, false));
    }

    #[test]
    fn the_maintenance_login_is_ctrl_alt_f2() {
        let vt2 = Some("XF86Switch_VT_2");
        assert!(maintenance_login_keys(vt2, 68, true, true, false));
        assert!(maintenance_login_keys(Some("F2"), 68, true, true, false));
        // Another keymap: the key's place still counts.
        assert!(maintenance_login_keys(None, 68, true, true, false));
        assert!(!maintenance_login_keys(vt2, 68, true, false, false));
        assert!(!maintenance_login_keys(vt2, 68, false, true, false));
        assert!(!maintenance_login_keys(vt2, 68, true, true, true));
        assert!(!maintenance_login_keys(Some("F1"), 67, true, true, false));
        assert!(!maintenance_login_keys(
            Some("XF86Switch_VT_3"),
            69,
            true,
            true,
            false
        ));
    }

    #[test]
    fn features_are_read_by_name() {
        let w = json!({"features": ["disks", "clock"]});
        assert!(has(&w, "disks"));
        assert!(!has(&w, "terminal"));
        assert!(!has(&json!({}), "disks"));
    }

    #[test]
    fn remote_access_is_read_only_with_the_feature() {
        let w = json!({"tunnel": {"on": true, "relay": "https://r.example/", "status": "online", "phones": 2},
                       "pairing": {"devices": [{"serial": "1", "remote": true}, {"serial": "2"}]}});
        let p = Phones::from_state(&w);
        assert_eq!(p.remote, None);
        assert!(p.paired[0].remote && !p.paired[1].remote);
        let mut w = w;
        w["features"] = json!(["tunnel"]);
        let r = Phones::from_state(&w).remote.unwrap();
        assert!(r.on);
        assert_eq!(
            (r.relay.as_str(), r.status.as_str(), r.phones),
            ("https://r.example/", "online", 2)
        );
        w["tunnel"] = json!({"on": false, "status": "off"});
        let r = Phones::from_state(&w).remote.unwrap();
        assert_eq!((r.on, r.relay.as_str(), r.phones), (false, "", 0));
        // After a restart: on, the kept relay, waiting for the archive.
        w["tunnel"] = json!({"on": true, "relay": "https://r.example/", "status": "locked"});
        let r = Phones::from_state(&w).remote.unwrap();
        assert_eq!(
            (r.on, r.relay.as_str(), r.status.as_str()),
            (true, "https://r.example/", "locked")
        );
    }

    #[test]
    fn the_check_mark_works_only_for_the_checked_relay() {
        let mut f = RelayFlow::default();
        assert!(!f.can_turn_on(""));
        assert!(!f.can_turn_on("https://relay.example.org"));
        f.passed("https://relay.example.org");
        assert!(f.can_turn_on(" https://relay.example.org "));
        // Any other text is not confirmed any more.
        f.edited("https://relay.example.org/x");
        assert!(!f.can_turn_on("https://relay.example.org"));
        f.passed("https://relay.example.org");
        f.edited("https://relay.example.org");
        assert!(f.can_turn_on("https://relay.example.org"));
        assert_eq!(f.wrong(), Strike::TryAgain);
        assert!(!f.can_turn_on("https://relay.example.org"));
    }

    #[test]
    fn five_wrong_relays_switch_it_off() {
        let mut f = RelayFlow::default();
        for _ in 0..RELAY_TRIES - 1 {
            assert_eq!(f.wrong(), Strike::TryAgain);
        }
        assert_eq!(f.wrong(), Strike::SwitchOff);
        // Then it starts again at zero.
        assert_eq!(f.wrong(), Strike::TryAgain);
        // A relay that passes clears the count.
        let mut g = RelayFlow::default();
        for _ in 0..RELAY_TRIES - 1 {
            g.wrong();
        }
        g.passed("https://r.example");
        for _ in 0..RELAY_TRIES - 1 {
            assert_eq!(g.wrong(), Strike::TryAgain);
        }
    }

    #[test]
    fn only_https_hosts_are_asked_about() {
        assert!(relay_looks_ok("https://relay.example.org"));
        assert!(relay_looks_ok("https://10.0.0.5:3340/"));
        for bad in [
            "",
            "relay.example.org",
            "http://relay.example.org",
            "https://",
            "https://.x",
            "https://a b",
            "ftp://x",
        ] {
            assert!(!relay_looks_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_paired_phone_s_sign_in_joins_its_row() {
        let w = json!({
            "phone": {"devices": [
                {"id": "a", "name": "Pixel 8", "os": "Android", "kind": "phone", "last_seen": "2026-12-14T10:00:00Z", "pairing": "2"},
                {"id": "b", "name": "Galaxy", "os": "Android", "kind": "phone", "pairing": null}]},
            "pairing": {"devices": [
                {"serial": "2", "name": "Pixel", "model": "Pixel 8", "connected": true, "last_seen": "2026-12-14T10:00:00Z"}]}
        });
        let p = Phones::from_state(&w);
        assert_eq!(p.devices.len(), 1);
        assert_eq!(p.devices[0].id, "b");
        assert!(p.paired[0].connected);
        assert_eq!(
            p.paired[0].last_seen.as_deref(),
            Some("2026-12-14T10:00:00Z")
        );
    }

    #[test]
    fn phones_skip_revoked_and_name_unknowns() {
        let w = json!({
            "phone": {"devices": [
                {"id": "a", "name": "Dana's phone", "os": "iOS", "kind": "phone", "last_seen": "2026-11-20T10:00:00Z"},
                {"name": "no id"}]},
            "pairing": {"strict": true, "devices": [
                {"serial": "1", "name": "Old", "revoked": true},
                {"serial": "2", "name": "Pixel", "model": "Pixel 8", "added": "2026-12-05T02:08:00Z"},
                {"serial": "3", "name": "Pixel", "added": ""}]}
        });
        let p = Phones::from_state(&w);
        assert_eq!(p.devices.len(), 1);
        assert_eq!(
            p.devices[0].last_seen.as_deref(),
            Some("2026-11-20T10:00:00Z")
        );
        assert_eq!(p.paired.len(), 2);
        assert_eq!(p.paired[0].serial, "2");
        assert_eq!(p.paired[0].added.as_deref(), Some("2026-12-05T02:08:00Z"));
        assert_eq!(p.paired[1].added, None);
        assert!(p.strict);
        assert!(!p.paired[0].connected);
        assert_eq!(device_line("", "", "A device"), "A device");
        assert_eq!(device_line("Dana", "iOS", "A device"), "Dana · iOS");
        assert_eq!(device_line("", "iOS", "A device"), "A device · iOS");
    }

    #[test]
    fn account_levels() {
        let a = Account::from_state(&json!({
            "lock": {"protection": "console"},
            "archive": {"state": "open", "recovery": "none"}
        }));
        assert!(!a.encrypted() && a.can_encrypt_later() && !a.strong());
        assert_eq!(a.protection_key(), "about.protection.console");
        let b = Account::from_state(&json!({
            "lock": {"protection": "password"},
            "archive": {"state": "open", "recovery": "set", "recovery_made": "2026-11-01T00:00:00Z"}
        }));
        assert!(b.encrypted() && b.recovery_set && !b.can_encrypt_later());
        // An installed pool says itself (owner 2026-11-29): unencrypted
        // with "console", or locked with an older "console" setup.
        let c = Account::from_state(&json!({"lock": {"protection": "console"}, "pool": "made",
            "archive": {"state": "open", "encrypted": false}}));
        assert!(!c.encrypted() && !c.can_encrypt_later());
        let d = Account::from_state(&json!({"lock": {"protection": "console"}, "pool": "made",
            "archive": {"state": "open", "encrypted": true}}));
        assert!(d.encrypted());
        assert_eq!(b.recovery_made.as_deref(), Some("2026-11-01T00:00:00Z"));
        let c = Account::from_state(&json!({"archive": {"serious": true}}));
        assert!(c.strong());
    }

    #[test]
    fn start_over_names_the_pool_disks_it_erases() {
        let w = json!({"archive": {"state": "open",
            "disks": ["WDC WD5000LPCX (500 GB)", " ", "SanDisk 3.2Gen1 (31 GB)"]}});
        assert_eq!(
            reset_erases(&w),
            ["WDC WD5000LPCX (500 GB)", "SanDisk 3.2Gen1 (31 GB)"]
        );
        // Live's folder archive, or an older alpd: nothing is erased.
        assert!(reset_erases(&json!({"archive": {"disks": []}})).is_empty());
        // Review S4: the last warning names the disks alpd found connected
        // when it issued the token.
        let last = reset_last(&json!({"confirm": "ab12", "erases": ["WDC (500 GB)", " "],
                                      "missing": ["SanDisk (31 GB)"]}));
        assert_eq!(
            last,
            ResetLast {
                token: "ab12".into(),
                erases: vec!["WDC (500 GB)".into()],
                missing: vec!["SanDisk (31 GB)".into()],
                safe_seconds: None,
                encrypted: false,
            }
        );
        // How long a safe delete takes, for the last screen (ADR 0097).
        let last = reset_last(&json!({"confirm": "a", "safe_seconds": 18000, "encrypted": true}));
        assert_eq!((last.safe_seconds, last.encrypted), (Some(18_000), true));
        // An older alpd answered only the token: no names, the state's list.
        assert_eq!(reset_last(&json!({"confirm": "ab12"})).erases.len(), 0);
        assert!(reset_erases(&json!({"archive": {"state": "open"}})).is_empty());
        let n = |v: &[&str]| list_names(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(n(&["A", "B"]), "A and B");
        assert_eq!(n(&["A", "B", "C"]), "A, B and C");
        assert_eq!(n(&["A"]), "A");
    }

    #[test]
    fn start_over_asks_only_when_there_is_an_archive_to_erase() {
        let k = |w: Value| ResetArchive::from_state(&w);
        assert_eq!(
            k(json!({"pool": "made", "archive": {"state": "open"}})),
            ResetArchive::Pool
        );
        assert_eq!(
            k(json!({"archive": {"state": "missing", "disks": ["WDC (500 GB)"]}})),
            ResetArchive::Pool
        );
        assert_eq!(
            k(json!({"archive": {"state": "open", "encrypted": true}})),
            ResetArchive::Folder
        );
        assert_eq!(
            k(json!({"archive": {"state": "open", "encrypted": false}})),
            ResetArchive::OpenFolder
        );
        assert_eq!(k(json!({"archive": {"state": "none"}})), ResetArchive::None);
        assert_eq!(k(json!({})), ResetArchive::None);
        assert!(ResetArchive::Pool.asks() && ResetArchive::Folder.asks());
        assert!(!ResetArchive::OpenFolder.asks() && !ResetArchive::None.asks());
    }

    #[test]
    fn start_over_texts_for_both_answers() {
        // Keep (the default): nothing of the archive is in the lose list,
        // the kept disks are, and the warning says what opens them again.
        let t = reset_texts(ResetArchive::Pool, true, false);
        assert_eq!(t.lose, ["reset.lose.index"]);
        assert_eq!(
            t.keep,
            [
                "reset.keep.pool",
                "reset.keep.disk",
                "reset.keep.computer",
                "reset.keep.phones"
            ]
        );
        assert_eq!(t.warn2, "reset.need.words");
        assert_eq!(
            (t.title, t.slide, t.ok),
            ("reset.1.title.keep", "reset.slide.keep", "reset.ok.keep")
        );
        assert_eq!(
            reset_texts(ResetArchive::Pool, false, false).warn2,
            "reset.need.pool.open"
        );
        assert_eq!(
            reset_texts(ResetArchive::Folder, true, false).warn2,
            "reset.need.folder"
        );
        // Erase: today's warnings (review S2: an open pool is only
        // formatted quickly).
        let t = reset_texts(ResetArchive::Pool, true, true);
        assert_eq!(t.lose, ["reset.lose.pool", "reset.lose.index"]);
        assert_eq!(t.keep, ["reset.keep.computer", "reset.keep.phones"]);
        assert_eq!((t.warn2, t.slide), ("reset.2.warn", "reset.slide"));
        let t = reset_texts(ResetArchive::Pool, false, true);
        assert_eq!(t.lose[0], "reset.lose.pool.open");
        assert_eq!(t.warn2, "reset.2.warn.pool.open");
        let t = reset_texts(ResetArchive::Folder, true, true);
        assert_eq!(t.lose, ["reset.lose.archive", "reset.lose.index"]);
        assert!(t.keep.contains(&"reset.keep.disk"));
        // Nothing to ask: "erase" cannot be chosen, the photos of an open
        // folder stay as normal files.
        let t = reset_texts(ResetArchive::OpenFolder, false, true);
        assert_eq!(t.lose, ["reset.lose.index"]);
        assert_eq!(t.keep[0], "reset.keep.archive.open");
        assert_eq!(t.slide, "reset.slide.keep");
        let t = reset_texts(ResetArchive::None, false, false);
        assert_eq!(t.warn2, "reset.2.warn.settings");
        assert!(
            !t.keep
                .iter()
                .any(|k| k.contains("archive") || k.contains("pool"))
        );
    }

    #[test]
    fn archive_disk_space() {
        let d = ArchiveDisk::from_state(&json!({
            "archive": {"state": "open", "size_bytes": 1000, "free_bytes": 250,
                        "place": {"label": "Photos"}}
        }));
        assert_eq!((d.used(), d.percent()), (750, 75));
        assert_eq!(d.place.as_deref(), Some("Photos"));
        assert!(!d.can_resume());
        assert!(ArchiveDisk::from_state(&json!({})).can_resume());
        assert_eq!(ArchiveDisk::default().percent(), 0);
    }

    #[test]
    fn scale_steps_map_both_ways() {
        let l = scale_list((3840, 2160), 1.0);
        assert_eq!(l, SCALE_STEPS);
        assert_eq!((l[0], l[l.len() - 1]), (0.25, 3.0));
        for s in SCALE_STEPS {
            assert_eq!(l[scale_index(&l, s)], s);
        }
        // A size of one's own stands in its place.
        let l = scale_list((1366, 768), 1.1);
        assert_eq!((l[scale_index(&l, 1.1)], l.len()), (1.1, 7));
        assert_eq!(scale_to_save(1.5, 1.5), Value::Null);
        assert_eq!(scale_to_save(1.1, 1.5), json!(1.1));
    }

    #[test]
    fn normal_text_is_what_suits_the_screen() {
        let sizes = |a, m| text_sizes(a, m).iter().map(|s| s.1).collect::<Vec<_>>();
        assert_eq!(sizes(2.0, 3.0), [1.7, 2.0, 2.5, 3.0]);
        assert_eq!(sizes(1.0, 1.88), [0.85, 1.0, 1.25, 1.5]);
        assert_eq!(sizes(1.25, 2.82), [1.06, 1.25, 1.5, 1.75]);
        assert_eq!(sizes(1.5, 2.82), [1.28, 1.5, 1.75, 2.25]);
        // No room for the larger ones, and nothing smaller than the least.
        assert_eq!(sizes(1.0, 1.25), [0.85, 1.0, 1.25]);
        assert_eq!(sizes(SCALE_STEPS[0], 1.0)[0], SCALE_STEPS[0]);
        let all = text_sizes(1.0, 3.0);
        assert_eq!((size_index(&all, 1.0), size_index(&all, 9.0)), (1, 3));
        assert_eq!((size_index(&all, 0.5), size_index(&all, 1.3)), (0, 2));
    }

    #[test]
    fn an_encrypted_archive_without_recovery_words_stays_on_home() {
        // Review should-fix 5: power cut between preparing the installed
        // archive and typing the words back: encrypted, no recovery code,
        // setup done. Home says so and it cannot be hidden.
        let w = json!({"network": {"online": true}, "archive": {"state": "open",
            "encrypted": true, "recovery": "none"}, "pool": "made",
            "lock": {"state": "open", "protection": "password"},
            "phone": {"paired": true}, "prefs": {"home_hide": ["recovery"]}});
        let steps: Vec<&str> = reminders(&w).iter().map(|(s, _)| *s).collect();
        assert!(steps.contains(&"recovery"), "{steps:?}");
        assert!(!note_hideable("recovery"));
        let mut done = w.clone();
        done["archive"]["recovery"] = json!("set");
        assert!(!reminders(&done).iter().any(|(s, _)| *s == "recovery"));
        let mut open_files = w.clone();
        open_files["archive"]["encrypted"] = json!(false);
        assert!(!reminders(&open_files).iter().any(|(s, _)| *s == "recovery"));
    }

    #[test]
    fn information_notices_can_be_hidden_problems_cannot() {
        let w = json!({"network": {"online": false}, "archive": {"state": "open"},
            "phone": {"paired": false, "server_url": null}, "prefs": {"home_hide": []}});
        let steps: Vec<&str> = reminders(&w).iter().map(|(s, _)| *s).collect();
        assert_eq!(steps, ["network", "phone"]);
        assert!(note_hideable("phone"));
        for s in ["network", "password", "where", "recovery", "pwreopen"] {
            assert!(!note_hideable(s), "{s}");
        }
        assert_eq!(home_hide_after(&[], "phone"), ["phone"]);
        assert_eq!(home_hide_after(&["phone".into()], "phone"), ["phone"]);
        // Hidden: gone from home; a problem stays even if listed.
        let w2 = json!({"network": {"online": false}, "archive": {"state": "open"},
            "phone": {"paired": false, "server_url": null},
            "prefs": {"home_hide": ["phone", "network"]}});
        let steps: Vec<&str> = reminders(&w2).iter().map(|(s, _)| *s).collect();
        assert_eq!(steps, ["network"]);
    }

    #[test]
    fn lock_screen_choices_keep_one_order() {
        let cur = vec!["backup".to_string(), "phones".to_string()];
        assert_eq!(
            lock_hide_after(&cur, "network", false),
            ["phones", "network", "backup"]
        );
        assert_eq!(lock_hide_after(&cur, "phones", true), ["backup"]);
        assert!(lock_hide_after(&[], "space", true).is_empty());
    }

    #[test]
    fn display_prefs_follow_features() {
        let w = json!({
            "features": ["idle_lock_pref", "display_modes"],
            "prefs": {"ui_scale": 1.5, "lock_hide": ["space"], "natural_scrolling": true},
            "console": {"idle_lock_seconds": 900}
        });
        let p = DisplayPrefs::from_state(&w);
        assert_eq!((p.scale, p.idle), (Some(1.5), 900));
        assert!(p.idle_pref && p.modes && !p.lock_hide_pref && !p.natural_pref);
        assert_eq!(p.lock_hide, ["space"]);
        assert_eq!(DisplayPrefs::from_state(&json!({})).idle, 300);
        // Light until the person chooses (ADR 0102).
        let dark = |prefs| DisplayPrefs::from_state(&json!({ "prefs": prefs })).dark;
        assert!(!dark(json!({})));
        assert!(dark(json!({"ui_dark": true})));
    }

    #[test]
    fn modes_and_revert_time() {
        let m = modes(&json!({"modes": [
            {"id": 1, "width": 1920, "height": 1080, "refresh": 59.93, "current": true, "native": true},
            {"id": 2, "width": 1280, "height": 720},
            {"bad": true}]}));
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].text(), "1920 × 1080");
        assert_eq!(m[1].text(), "1280 × 720");
        assert!(m[0].current && m[0].native);
        let d = distinct(modes(&json!({"modes": [
            {"id": 1, "width": 1920, "height": 1080, "refresh": 144.0},
            {"id": 2, "width": 1920, "height": 1080, "refresh": 60.0, "current": true},
            {"id": 3, "width": 1280, "height": 720, "refresh": 60.0},
            {"id": 4, "width": 1280, "height": 720, "refresh": 50.0}]})));
        assert_eq!(d.iter().map(|m| m.id).collect::<Vec<_>>(), [2, 3]);
        assert_eq!(revert_in(&json!({"revert_in": 2})), 5);
        assert_eq!(revert_in(&json!({"revert_in": 99})), 30);
        assert_eq!(revert_in(&json!({})), 15);
    }

    #[test]
    fn reminders_follow_the_state() {
        let w = json!({
            "network": {"online": false},
            "lock": {"state": "ready", "protection": "strong"},
            "archive": {"state": "open", "recovery": "none"},
            "phone": {"paired": false}
        });
        let r: Vec<&str> = reminders(&w).iter().map(|x| x.0).collect();
        assert_eq!(r, ["network", "phone", "recovery"]);
        let done = json!({
            "network": {"online": true}, "lock": {"protection": "password"},
            "archive": {"state": "open", "recovery": "set", "password_reopen": true},
            "phone": {"paired": true}
        });
        assert!(reminders(&done).is_empty());
        let none = json!({"network": {"online": true}, "archive": {"state": "none"}});
        assert_eq!(reminders(&none)[0], ("where", "rem.where"));
        let reopen = json!({
            "network": {"online": true}, "lock": {"protection": "password"},
            "archive": {"state": "open", "password_reopen": false},
            "phone": {"paired": true}
        });
        let earlier = json!({
            "network": {"online": true}, "lock": {"protection": "none"},
            "archive": {"state": "open", "encrypted": false, "earlier_settings": true},
            "phone": {"paired": true}
        });
        assert_eq!(reminders(&earlier), [("earlier", "rem.earlier")]);
        // No words yet on an encrypted archive: recovery first, then this.
        let r: Vec<&str> = reminders(&reopen).iter().map(|x| x.0).collect();
        assert_eq!(r, ["recovery", "pwreopen"]);
        // Recovery is listed by needs_you on its own, not twice.
        let n = needs_you(&w);
        // A missing archive names its disk when alpd knows it.
        let gone = json!({"archive": {"state": "missing", "missing_disks": ["WDC X (2.0 TB)"]}});
        assert_eq!(needs_you(&gone)[0].0, "needs.disk.named");
        assert_eq!(missing_disks(&gone), "WDC X (2.0 TB)");
        let unknown = json!({"archive": {"state": "missing", "missing_disks": []}});
        assert_eq!(needs_you(&unknown)[0].0, "needs.disk");
        assert!(n.iter().all(|x| x.2 != "recovery") || w["lock"]["protection"] == "strong");
    }

    #[test]
    fn disk_list_orders_and_locks() {
        let v = json!({"disks": [
            {"id": "i", "name": "nvme0n1", "model": "Internal", "kind": "internal", "role": "other"},
            {"id": "u", "name": "sdb", "model": "SanDisk", "kind": "external", "role": "other",
             "size_bytes": 32_000_000_000u64, "safe_to_remove": true,
             "parts": [{"partuuid": "p1", "label": "USB", "fs": "exfat", "size_bytes": 1}]},
            {"id": "b", "name": "sdc", "kind": "external", "role": "backup", "lock": "backup"}]});
        let d = disks(&v);
        assert_eq!(
            d.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
            ["u", "b", "i"]
        );
        assert!(d[0].can_format() && d[0].can_eject());
        assert_eq!(d[0].start_label(), "USB");
        assert_eq!(d[0].title(), "SanDisk");
        assert!(!d[1].can_format() && !d[1].can_eject());
        assert_eq!(d[1].lock_hint_key(), "disks.lock.backup");
        // Owner report 0.2.89: the archive's disk says why it is locked
        // and what to do; it can still be ejected while not open.
        for (lock, key, eject) in [
            ("archive_locked", "disks.lock.archive_locked", true),
            ("archive_closed", "disks.lock.archive_closed", true),
            ("stick", "disks.lock.startover", false),
        ] {
            let v = json!({"disks": [{"id": "b", "name": "sdc", "kind": "external",
                                       "role": "backup", "lock": lock}]});
            let d = &disks(&v)[0];
            assert_eq!(d.lock_hint_key(), key, "{lock}");
            assert!(!d.can_format(), "{lock}");
            assert_eq!(d.can_eject(), eject, "{lock}");
        }
        assert_eq!(d[1].title(), "sdc");
        assert!(d[2].offline() && d[2].lock.as_deref() == Some("internal_live"));
        assert_eq!(d[0].part_ids(), ["p1"]);
        // 0.2.89 alpd: a computer's own disk with no lock is usable.
        let v = json!({"disks": [
            {"id": "i", "name": "sda", "kind": "internal", "role": "other", "lock": null}]});
        let d = disks(&v);
        assert!(!d[0].offline() && d[0].can_format() && !d[0].can_eject());
    }

    #[test]
    fn partition_bar_blocks() {
        let d = disks(
            &json!({"disks": [{"id": "u", "kind": "external", "role": "other",
            "size_bytes": 1000, "parts": [{"size_bytes": 400}, {"size_bytes": 300}]}]}),
        )
        .remove(0);
        let s = segments(&d);
        assert_eq!(s.len(), 3);
        assert_eq!((s[0].role, s[0].weight), ("other", 400));
        assert_eq!((s[2].role, s[2].weight, s[2].part), ("free", 300, None));
        let empty = disks(&json!({"disks": [{"id": "e", "size_bytes": 50}]})).remove(0);
        assert_eq!(segments(&empty).len(), 1);
        assert_eq!(segments(&empty)[0].role, "free");
    }

    #[test]
    fn labels_are_checked() {
        assert!(label_ok("USB 2-a_b"));
        assert!(!label_ok(""));
        assert!(!label_ok("twelve chars"));
        assert!(!label_ok("bad/slash"));
    }

    #[test]
    fn format_body_names_what_was_shown() {
        let d = disks(
            &json!({"disks": [{"id": "u", "name": "sdb", "kind": "external",
            "parts": [{"partuuid": "p1"}, {"partuuid": "p2"}]}]}),
        )
        .remove(0);
        let est = estimate(&json!({"confirm": "tok"}));
        let b = format_body(&d, "pw", "MY DISK", "exfat", &est);
        assert_eq!(b["partuuids"], json!(["p1", "p2"]));
        assert_eq!(
            (&b["mode"], &b["confirm"], &b["label"]),
            (&json!("quick"), &json!("tok"), &json!("MY DISK"))
        );
        assert!(
            format_body(&d, "pw", "", "ext4", &est)
                .get("label")
                .is_none()
        );
        // No operating system: no os_erase; with one: the flag goes along.
        assert!(b.get("os_erase").is_none());
        let os = estimate(&json!({"confirm": "tok", "warnings": ["alparchive_folder", "windows"]}));
        assert!(os.needs_os_confirm());
        assert_eq!(
            format_body(&d, "pw", "", "ext4", &os)["os_erase"],
            json!(true)
        );
    }

    #[test]
    fn jobs_are_found_by_id() {
        let w = json!({"archive": {"job": {"id": "disk.format", "state": "running", "percent": 40,
            "message": "Erasing", "seconds_left": 90, "can_cancel": true, "step": "erasing"}}});
        let j = job(&w, "disk.format").unwrap();
        assert_eq!((j.percent, j.seconds_left), (40, Some(90)));
        assert!(job(&w, "reset").is_none());
    }

    #[test]
    fn files_kinds_and_sizes() {
        assert_eq!(kind_of("IMG_1.JPG"), Kind::Image);
        assert_eq!(kind_of("a.mp4"), Kind::Video);
        assert_eq!(kind_of("notes.txt"), Kind::Text);
        assert_eq!(kind_of("archive.zip"), Kind::Other);
        assert_eq!(kind_of("noext"), Kind::Other);
        assert_eq!(file_size(850), "850 B");
        assert_eq!(file_size(12_400), "12 KB");
        assert_eq!(file_size(3_400_000), "3.4 MB");
        let l = listing(
            &json!({"entries": [{"name": "DCIM", "dir": true}, {"name": "a.txt", "size_bytes": 5}], "truncated": true, "skipped": 2}),
        );
        assert_eq!((l.entries.len(), l.truncated, l.skipped), (2, true, 2));
        assert!(l.entries[0].dir);
        let m = media(&json!({"media": [{"id": "m1", "label": "", "refused": "btrfs"}, {"x": 1}]}));
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].refused.as_deref(), Some("btrfs"));
        assert!(m[0].label.is_none());
    }

    #[test]
    fn terminal_address_must_be_the_local_port() {
        assert!(terminal_url_ok("http://127.0.0.1:8413/abc123/"));
        assert!(!terminal_url_ok("http://127.0.0.1:8411/abc/"));
        assert!(!terminal_url_ok("http://evil.example/"));
        assert!(!terminal_url_ok("http://127.0.0.1:8413@evil.example/"));
        assert!(!terminal_url_ok("https://127.0.0.1:8413/x"));
    }

    fn word(k: &str) -> String {
        format!("T:{k}")
    }

    #[test]
    fn messages_follow_the_state_and_resolve() {
        let mut log = ErrLog::default();
        let w = json!({"network": {"online": false}, "archive": {"state": "open"}});
        assert!(log.sync(&w, 100, &word));
        assert_eq!(log.list.len(), 1);
        assert_eq!(log.list[0].text, "T:status.warn.network");
        assert_eq!(log.tone(), Some(Lv::Warn));
        log.mark_seen(200);
        assert_eq!(log.tone(), None);
        // The same state again changes nothing.
        assert!(!log.sync(&w, 300, &word));
        // The problem goes away: the entry stays, marked resolved.
        let ok = json!({"network": {"online": true}, "archive": {"state": "open"}});
        assert!(log.sync(&ok, 400, &word));
        assert!(log.list[0].resolved);
        // It comes back: shown again as new, above what came meanwhile.
        let mut other = log.list[0].clone();
        other.id = "x".into();
        log.add(other, 450);
        assert!(log.sync(&w, 500, &word));
        assert_eq!(log.list.len(), 2);
        assert_ne!(log.list[0].id, "x");
        assert!(!log.list[0].resolved);
        assert_eq!(log.list[0].time, 500);
    }

    /// ALP-STO-001 says where to go, only when the disk can be replaced.
    #[test]
    fn a_broken_disk_message_says_where_to_replace_it() {
        for (replaces, detail) in [
            (json!("Old disk"), "gone T:replace.alert"),
            (Value::Null, "gone"),
        ] {
            let mut log = ErrLog::default();
            log.sync(
                &json!({"network": {"online": true}, "archive": {"state": "open",
                    "replaces": replaces, "error": {"key": "archive.disk_missing",
                    "code": "ALP-STO-001", "message": "gone"}}}),
                10,
                &word,
            );
            let m = log.list.iter().find(|m| m.id == "st:arch.error").unwrap();
            let detail = if crate::awaiting::REPLACE_DISK {
                detail
            } else {
                "gone"
            };
            assert_eq!(m.detail.as_deref(), Some(detail));
        }
    }

    #[test]
    fn messages_take_errors_events_and_screen_failures() {
        let mut log = ErrLog::default();
        let w = json!({
            "network": {"online": true},
            "archive": {"state": "open", "error": {"key": "x", "code": "E123", "message": "boom"}}
        });
        log.sync(&w, 10, &word);
        let a = log.list.iter().find(|m| m.id == "st:arch.error").unwrap();
        assert_eq!(
            (a.code.as_deref(), a.detail.as_deref()),
            (Some("E123"), Some("boom"))
        );
        assert!(log.add(Msg::new("", Lv::Bad, "An action failed"), 20));
        assert!(log.list[0].id.starts_with('c'));
        // Two failures of the same action make two entries (own ids).
        assert!(log.add(Msg::new("", Lv::Bad, "An action failed"), 21));
        assert_eq!(
            log.list
                .iter()
                .filter(|m| m.text == "An action failed")
                .count(),
            2
        );
    }

    #[test]
    fn the_saver_choice_is_kept_in_a_file() {
        assert!(!LocalPrefs::parse("garbage").saver);
        assert!(LocalPrefs::parse(r#"{"saver": true}"#).saver);
        let dir = std::env::temp_dir().join(format!("alp-screen-test-{}", std::process::id()));
        let file = dir.join("p").join("prefs.json");
        LocalPrefs {
            saver: true,
            activity: false,
        }
        .save(&file)
        .unwrap();
        assert!(LocalPrefs::load(&file).saver);
        assert!(!LocalPrefs::load(&dir.join("none.json")).saver);
        // Live activity: off unless chosen, kept beside the saver choice.
        assert!(!LocalPrefs::load(&file).activity);
        assert!(!LocalPrefs::parse(r#"{"saver": true}"#).activity);
        let both = LocalPrefs {
            saver: false,
            activity: true,
        };
        both.save(&file).unwrap();
        assert_eq!(LocalPrefs::load(&file), both);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn idle_rule_waits_longer_in_the_gallery() {
        assert!(idle_over(300, 300, false));
        assert!(!idle_over(300, 299, false));
        assert!(!idle_over(300, 900, true));
        assert!(idle_over(300, 1800, true));
    }

    #[test]
    fn disk_item_rules_table() {
        fn item(kind: &str, lock: Option<&str>, id: &str) -> DiskItem {
            DiskItem {
                id: id.to_string(),
                name: "sdb".to_string(),
                model: "".to_string(),
                size_bytes: 1,
                kind: kind.to_string(),
                role: "other".to_string(),
                parts: vec![],
                health: None,
                level: None,
                temperature_c: None,
                safe_to_remove: false,
                alp_archive: false,
                os: None,
                facts: crate::diskfacts::Facts::default(),
                lock: lock.map(|s| s.to_string()),
            }
        }

        let kinds = ["stick", "external", "internal"];
        let locks = [
            None,
            Some("stick"),
            Some("backup"),
            Some("write_protected"),
            Some("open"),
            Some("internal_live"),
        ];
        let ids = ["", "sdb-3"];

        for kind in &kinds {
            for lock in &locks {
                for id in &ids {
                    let d = item(kind, *lock, id);
                    let expected_format = lock.is_none() && *kind != "stick" && !id.is_empty();
                    assert!(
                        d.can_format() == expected_format,
                        "can_format mismatch: kind={}, lock={:?}, id={}",
                        kind,
                        lock,
                        id
                    );
                    let expected_eject = *kind == "external"
                        && !matches!(
                            lock.as_deref(),
                            Some("stick") | Some("backup") | Some("open")
                        );
                    assert!(
                        d.can_eject() == expected_eject,
                        "can_eject mismatch: kind={}, lock={:?}, id={}",
                        kind,
                        lock,
                        id
                    );
                }
            }
        }
    }

    #[test]
    fn disk_item_rules_table_bug() {
        fn item(kind: &str, lock: Option<&str>, id: &str) -> DiskItem {
            DiskItem {
                id: id.to_string(),
                name: "sdb".to_string(),
                model: "".to_string(),
                size_bytes: 1,
                kind: kind.to_string(),
                role: "other".to_string(),
                parts: vec![],
                health: None,
                level: None,
                temperature_c: None,
                safe_to_remove: false,
                alp_archive: false,
                os: None,
                facts: crate::diskfacts::Facts::default(),
                lock: lock.map(|s| s.to_string()),
            }
        }

        assert!(
            !item("external", Some("stick"), "sdb-3").can_eject(),
            "should not eject when lock is stick"
        );
    }

    #[test]
    fn label_ok_and_start_label_edges() {
        // label_ok edge cases
        assert!(!label_ok(""), "empty string");
        assert!(label_ok("A"), "single character");
        assert!(label_ok("ABCDEFGHIJK"), "11 characters");
        assert!(!label_ok("ABCDEFGHIJKL"), "12 characters");
        assert!(label_ok("My Disk"), "\"My Disk\"");
        assert!(label_ok("a_b-c"), "\"a_b-c\"");
        assert!(!label_ok("\u{e9}"), "non‑ASCII letter");
        assert!(!label_ok("a\tb"), "tab character");
        assert!(!label_ok("\u{1F600}"), "emoji");
        assert!(!label_ok("a.b"), "dot");
        assert!(!label_ok("a/b"), "slash");
        assert!(label_ok(&" ".repeat(11)), "11 spaces");

        // start_label with no parts
        let disk0 = DiskItem {
            id: "sdb-0".into(),
            name: "sdb".into(),
            model: "".into(),
            size_bytes: 1,
            kind: "external".into(),
            role: "other".into(),
            parts: vec![],
            health: None,
            level: None,
            temperature_c: None,
            safe_to_remove: false,
            alp_archive: false,
            os: None,
            facts: crate::diskfacts::Facts::default(),
            lock: None,
        };
        assert_eq!(disk0.start_label(), "", "no parts");

        // start_label with first part label valid
        let disk1 = DiskItem {
            id: "sdb-1".into(),
            name: "sdb".into(),
            model: "".into(),
            size_bytes: 1,
            kind: "external".into(),
            role: "other".into(),
            parts: vec![
                Part {
                    partuuid: "p1".into(),
                    label: "Backup".into(),
                    name: "p1".into(),
                    fs: "ext4".into(),
                    size_bytes: 1,
                },
                Part {
                    partuuid: "p2".into(),
                    label: "Other".into(),
                    name: "p2".into(),
                    fs: "ext4".into(),
                    size_bytes: 1,
                },
            ],
            health: None,
            level: None,
            temperature_c: None,
            safe_to_remove: false,
            alp_archive: false,
            os: None,
            facts: crate::diskfacts::Facts::default(),
            lock: None,
        };
        assert_eq!(disk1.start_label(), "Backup", "first valid label");
        let mut old = disk1.clone();
        old.alp_archive = true;
        assert_eq!(old.start_label(), "", "an archive's own name");
        old.alp_archive = false;
        old.parts[0].label = "alp-pool".into();
        assert_eq!(old.start_label(), "", "what an older version left");

        // start_label with first label invalid, second valid
        let disk2 = DiskItem {
            id: "sdb-2".into(),
            name: "sdb".into(),
            model: "".into(),
            size_bytes: 1,
            kind: "external".into(),
            role: "other".into(),
            parts: vec![
                Part {
                    partuuid: "p1".into(),
                    label: "my.disk".into(),
                    name: "p1".into(),
                    fs: "ext4".into(),
                    size_bytes: 1,
                },
                Part {
                    partuuid: "p2".into(),
                    label: "Backup".into(),
                    name: "p2".into(),
                    fs: "ext4".into(),
                    size_bytes: 1,
                },
            ],
            health: None,
            level: None,
            temperature_c: None,
            safe_to_remove: false,
            alp_archive: false,
            os: None,
            facts: crate::diskfacts::Facts::default(),
            lock: None,
        };
        assert_eq!(disk2.start_label(), "", "first invalid label, second valid");

        // start_label with first label empty
        let disk3 = DiskItem {
            id: "sdb-3".into(),
            name: "sdb".into(),
            model: "".into(),
            size_bytes: 1,
            kind: "external".into(),
            role: "other".into(),
            parts: vec![Part {
                partuuid: "p1".into(),
                label: "".into(),
                name: "p1".into(),
                fs: "ext4".into(),
                size_bytes: 1,
            }],
            health: None,
            level: None,
            temperature_c: None,
            safe_to_remove: false,
            alp_archive: false,
            os: None,
            facts: crate::diskfacts::Facts::default(),
            lock: None,
        };
        assert_eq!(disk3.start_label(), "", "first empty label");
    }

    #[test]
    fn account_and_device_helpers_edges() {
        use serde_json::json;

        // ---------- has() edge cases ----------
        assert!(!has(&json!({}), "clock_sync"), "missing features");
        assert!(
            !has(&json!({"features": true}), "clock_sync"),
            "features true"
        );
        assert!(
            !has(&json!({"features": "disks"}), "clock_sync"),
            "features string"
        );
        assert!(
            !has(&json!({"features": {"disks": true}}), "clock_sync"),
            "features object"
        );
        assert!(
            !has(&json!({"features": [true, 1, null]}), "true"),
            "non-string true"
        );
        assert!(
            !has(&json!({"features": [true, 1, null]}), "1"),
            "non-string 1"
        );
        assert!(
            !has(&json!({"features": ["Disks"]}), "disks"),
            "case mismatch"
        );
        assert!(has(&json!({"features": ["disks"]}), "disks"), "exact match");
        assert!(!has(&json!({"features": ["disks"]}), ""), "empty feature");

        // ---------- device_line() edge cases ----------
        assert_eq!(
            device_line("", "Android", "Phone"),
            "Phone · Android",
            "empty name uses unknown, os appended"
        );
        assert_eq!(
            device_line("Phone", "", "Unknown"),
            "Phone",
            "empty os returns name"
        );
        assert_eq!(
            device_line("", "", "Unknown"),
            "Unknown",
            "both empty uses unknown"
        );
        let long_name = "x".repeat(500);
        let expected = format!("{long_name} · Android");
        assert_eq!(
            device_line(&long_name, "Android", ""),
            expected,
            "very long name with os"
        );
        assert_eq!(device_line("", "", ""), "", "all empty strings");

        // ---------- Account helper edge cases ----------
        let none = Account {
            protection: None,
            ..Account::default()
        };
        assert!(!none.encrypted(), "none encrypted");
        assert!(!none.strong(), "none strong");
        // Unknown protection (before the password is chosen): not offered.
        assert!(!none.can_encrypt_later(), "none can_encrypt_later");
        assert_eq!(
            none.protection_key(),
            "about.protection.none",
            "none protection_key"
        );

        let none_locked_false = Account {
            protection: None,
            locked: Some(false),
            ..Account::default()
        };
        assert!(
            !none_locked_false.encrypted(),
            "none locked false encrypted"
        );

        let none_locked_true = Account {
            protection: None,
            locked: Some(true),
            ..Account::default()
        };
        assert!(none_locked_true.encrypted(), "none locked true encrypted");

        let none_prot = Account {
            protection: Some("none".into()),
            ..Account::default()
        };
        assert!(!none_prot.encrypted(), "none protection encrypted");
        assert!(!none_prot.strong(), "none protection strong");
        assert!(
            none_prot.can_encrypt_later(),
            "none protection can_encrypt_later"
        );
        assert_eq!(
            none_prot.protection_key(),
            "about.protection.none",
            "none protection_key"
        );

        let console = Account {
            protection: Some("console".into()),
            ..Account::default()
        };
        assert!(!console.encrypted(), "console encrypted");
        assert!(!console.strong(), "console strong");
        assert!(console.can_encrypt_later(), "console can_encrypt_later");
        assert_eq!(
            console.protection_key(),
            "about.protection.console",
            "console protection_key"
        );

        let password = Account {
            protection: Some("password".into()),
            ..Account::default()
        };
        assert!(password.encrypted(), "password encrypted");
        assert!(!password.strong(), "password strong");
        assert!(!password.can_encrypt_later(), "password can_encrypt_later");
        assert_eq!(
            password.protection_key(),
            "about.protection.password",
            "password protection_key"
        );

        let strong = Account {
            protection: Some("strong".into()),
            ..Account::default()
        };
        assert!(strong.encrypted(), "strong encrypted");
        assert!(strong.strong(), "strong strong");
        assert!(!strong.can_encrypt_later(), "strong can_encrypt_later");
        assert_eq!(
            strong.protection_key(),
            "about.protection.strong",
            "strong protection_key"
        );

        let weird = Account {
            protection: Some("weird".into()),
            ..Account::default()
        };
        assert!(!weird.encrypted(), "weird encrypted");
        assert!(!weird.strong(), "weird strong");
        assert!(!weird.can_encrypt_later(), "weird can_encrypt_later");
        assert_eq!(
            weird.protection_key(),
            "about.protection.weird",
            "weird protection_key"
        );

        let strong_locked_false = Account {
            protection: Some("strong".into()),
            locked: Some(false),
            ..Account::default()
        };
        assert!(
            !strong_locked_false.encrypted(),
            "strong locked false encrypted"
        );

        let none_locked_true = Account {
            protection: Some("none".into()),
            locked: Some(true),
            ..Account::default()
        };
        assert!(none_locked_true.encrypted(), "none locked true encrypted");

        let none_serious_true = Account {
            protection: Some("none".into()),
            serious: true,
            ..Account::default()
        };
        assert!(none_serious_true.strong(), "none serious true strong");

        let none_on_pool_true = Account {
            protection: Some("none".into()),
            on_pool: true,
            ..Account::default()
        };
        assert!(
            !none_on_pool_true.can_encrypt_later(),
            "none on_pool true can_encrypt_later"
        );

        let console_on_pool_true = Account {
            protection: Some("console".into()),
            on_pool: true,
            ..Account::default()
        };
        assert!(
            !console_on_pool_true.can_encrypt_later(),
            "console on_pool true can_encrypt_later"
        );
    }

    #[test]
    fn errlog_m2_acceptance() {
        let mut l = ErrLog::default();
        let mk = |id: &str, lv: Lv, key: Option<&str>| {
            let mut m = Msg::new(id, lv, id);
            m.key = key.map(str::to_string);
            m
        };
        l.add(mk("a", Lv::Info, None), 10);
        l.add(mk("need:x", Lv::Info, None), 11);
        l.add(mk("c", Lv::Info, Some("password.change")), 12);
        l.clear(20);
        assert_eq!(l.list.len(), 3, "clear keeps the list");
        let ids = |v: Vec<&Msg>| v.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(l.window_rows()), ["c", "need:x"]);
        l.add(mk("b", Lv::Bad, None), 21);
        assert_eq!(ids(l.window_rows()), ["b", "c", "need:x"]);
        assert!(l.resolve("need:x"));
        assert!(l.dismiss("c"));
        assert!(!l.dismiss("c"));
        assert!(!l.dismiss("nope"));
        assert_eq!(ids(l.window_rows()), ["b"]);
        assert!(l.lock_alerts().is_empty());
    }

    #[test]
    fn sweep_set_untested() {
        use serde_json::json;

        // Account::strong
        let w = json!({
            "lock": {"protection": "strong"},
            "archive": {"state":"open","recovery":"set"},
            "pool": "made"
        });
        let acc = Account::from_state(&w);
        assert!(acc.strong(), "strong protection when protection=strong");
        let w2 = json!({
            "lock": {"protection": "password"},
            "archive": {"serious": true}
        });
        let acc2 = Account::from_state(&w2);
        assert!(acc2.strong(), "serious true makes strong");

        // Account::can_encrypt_later
        let w3 = json!({"lock": {"protection": null}, "pool": "made"});
        let acc3 = Account::from_state(&w3);
        assert!(!acc3.can_encrypt_later(), "on_pool true blocks");
        let w4 = json!({"lock": {"protection": null}, "pool": null});
        let acc4 = Account::from_state(&w4);
        assert!(
            !acc4.can_encrypt_later(),
            "no level chosen yet: not offered"
        );

        // Account::protection_key
        assert_eq!(
            acc.protection_key(),
            "about.protection.strong",
            "key with protection"
        );
        let w5 = json!({});
        let acc5 = Account::from_state(&w5);
        assert_eq!(
            acc5.protection_key(),
            "about.protection.none",
            "key with None"
        );

        // ArchiveDisk percent
        let wd = json!({
            "archive": {"state":"open","size_bytes":100,"free_bytes":20},
            "pool": "made",
            "home": {"place": null}
        });
        let disk = ArchiveDisk::from_state(&wd);
        assert_eq!(disk.percent(), 80, "percent 80");
        let wd2 = json!({"archive":{"state":"open","size_bytes":0,"free_bytes":0}});
        let disk2 = ArchiveDisk::from_state(&wd2);
        assert_eq!(disk2.percent(), 0, "size zero percent 0");

        // DisplayPrefs::from_state missing fields
        let wp = json!({});
        let dp = DisplayPrefs::from_state(&wp);
        assert_eq!(dp.scale, None, "scale missing");
        assert_eq!(dp.idle, 300, "default idle");
        assert_eq!(dp.lock_hide, Vec::<String>::new(), "default lock_hide");
        assert_eq!(dp.natural_scrolling, None, "natural_scrolling missing");
        assert!(!dp.idle_pref, "idle_pref missing");
        assert!(!dp.lock_hide_pref, "lock_hide_pref missing");
        assert!(!dp.modes, "modes missing");
        assert!(!dp.natural_pref, "natural_pref missing");
        assert_eq!(dp.auto_scale, None, "auto_scale missing");

        // lock_hide_after empty current (buggy behaviour)
        let lh = lock_hide_after(&[], "phones", false);
        assert_eq!(
            lh,
            vec!["phones"],
            "buggy lock_hide_after: item hidden returns item"
        );

        // Mode::text
        let m = Mode {
            width: 1920,
            height: 1080,
            id: 1,
            refresh: None,
            current: false,
            native: false,
        };
        assert_eq!(m.text(), "1920 × 1080", "mode text");

        // distinct empty
        assert_eq!(distinct(vec![]), Vec::<Mode>::new(), "distinct empty");

        // modes with missing fields
        let vm = json!({"modes":[{"id":1,"width":1920,"height":1080,"current":true}]});
        let modes_vec = modes(&vm);
        assert_eq!(modes_vec.len(), 1);
        assert_eq!(modes_vec[0].id, 1);
        assert_eq!(modes_vec[0].width, 1920);
        assert_eq!(modes_vec[0].height, 1080);
        assert!(!modes_vec[0].refresh.is_some(), "missing refresh");

        // revert_in default and clamps
        let vrev = json!({});
        assert_eq!(revert_in(&vrev), 15, "default revert_in");
        let vrev2 = json!({"revert_in":3});
        assert_eq!(revert_in(&vrev2), 5, "clamp low");
        let vrev3 = json!({"revert_in":50});
        assert_eq!(revert_in(&vrev3), 30, "clamp high");

        // chain_member false
        let wchain = json!({"chain":{"state":"nonmember"}});
        assert!(!chain_member(&wchain), "non-member not member");

        // note_hideable false
        assert!(!note_hideable("other"), "other not hideable");

        // home_hidden missing
        let whome = json!({});
        assert!(home_hidden(&whome).is_empty(), "empty home_hidden");

        // disks missing fields
        let vd = json!({"disks":[{"kind":"external","id":"disk1"}]});
        let ds = disks(&vd);
        assert_eq!(ds.len(), 1);
        assert_eq!(ds[0].kind, "external");
        assert_eq!(ds[0].id, "disk1");
        assert_eq!(ds[0].name, "");
        assert_eq!(ds[0].model, "");
        assert_eq!(ds[0].parts.len(), 0);

        // label_ok edges
        assert!(label_ok("abc def"), "valid spaces");
        assert!(!label_ok(""), "empty not ok");
        assert!(!label_ok("abcdefghijkl"), "12 chars not ok");
        assert!(label_ok("A1-2_B"), "valid chars");

        // estimate missing fields
        let ves = json!({});
        let est = estimate(&ves);
        assert_eq!(est.size_bytes, 0);
        assert_eq!(est.bytes_used, 0);
        assert_eq!(est.files, None);
        assert_eq!(est.warnings, Vec::<String>::new());
        assert_eq!(est.quick_text, None);
        assert_eq!(est.photos_not_in_archive, 0);

        // format_body no label
        let disk3 = DiskItem {
            id: "d".into(),
            name: "".into(),
            model: "".into(),
            size_bytes: 0,
            kind: "external".into(),
            role: "".into(),
            parts: vec![],
            health: None,
            level: None,
            temperature_c: None,
            safe_to_remove: false,
            alp_archive: false,
            os: None,
            facts: crate::diskfacts::Facts::default(),
            lock: None,
        };
        let est3 = Estimate::default();
        let fb = format_body(&disk3, "pw", "", "extfs", &est3);
        assert!(!fb.get("label").is_some(), "no label field");

        // job missing fields
        let wjob = json!({"archive":{"job":{}}});
        assert!(job(&wjob, "id").is_none(), "missing id");

        // segments zero parts
        let d0 = DiskItem {
            id: "".into(),
            name: "".into(),
            model: "".into(),
            size_bytes: 0,
            kind: "internal".into(),
            role: "".into(),
            parts: vec![],
            health: None,
            level: None,
            temperature_c: None,
            safe_to_remove: false,
            alp_archive: false,
            os: None,
            facts: crate::diskfacts::Facts::default(),
            lock: None,
        };
        let seg0 = segments(&d0);
        assert_eq!(seg0.len(), 1);
        assert_eq!(seg0[0].role, "free");
        assert_eq!(seg0[0].weight, 1);
        assert!(seg0[0].part.is_none());

        // listing missing fields
        let vlist = json!({});
        let lst = listing(&vlist);
        assert!(lst.entries.is_empty());
        assert!(!lst.truncated);
        assert_eq!(lst.skipped, 0);
    }

    #[test]
    fn how_the_file_manager_ended_is_a_message() {
        let state = serde_json::json!({"events": [
            {"at": 1, "kind": "file_manager", "result": "written"},
            {"at": 2, "kind": "file_manager", "result": "unwritten"},
            {"at": 3, "kind": "file_manager", "result": "new"}
        ]});
        let mut log = super::ErrLog::default();
        log.sync(&state, 100, &|key| key.to_owned());
        let of = |at: u64| {
            let mut l = log.list.iter();
            l.find(|m| m.time == at)
                .map(|m| (m.level, m.detail.clone().unwrap()))
        };
        assert_eq!(
            of(1),
            Some((Lv::Info, "fileman.ended.written.many".to_string()))
        );
        assert_eq!(
            of(2),
            Some((Lv::Bad, "fileman.ended.unwritten.many".to_string()))
        );
        assert_eq!(of(3), None);
        // Changes that did not all arrive light the bell.
        assert_eq!(log.kind_dot(), Some(crate::msgkind::Kind::Error));
    }

    #[test]
    fn pool_check_event_shows_its_own_title() {
        let en: serde_json::Value =
            serde_json::from_str(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        let state = serde_json::json!({"events": [
            {"at": 1, "kind": "pool.check", "result": "done"},
            {"at": 2, "kind": "pool.check", "result": "failed"},
            {"at": 3, "kind": "password.change", "result": "done"}
        ]});
        let mut log = super::ErrLog::default();
        log.sync(&state, 100, &|key| {
            en[key].as_str().unwrap_or(key).to_owned()
        });

        let pool = log.list.iter().find(|m| m.id == "sv:1:pool.check").unwrap();
        assert_eq!(pool.text, "Photo disk check");
        assert_eq!(pool.detail.as_deref(), Some("The photo disks were checked"));
        // It is no change to warn about on the lock page; a password is.
        let alerts = log.lock_alerts();
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].id, "sv:3:password.change");
        assert_eq!(alerts[0].text, en["ev.password.change"].as_str().unwrap());
        let events = log.list.iter().filter(|m| m.id.starts_with("sv:")).count();
        assert_eq!(events, 2, "a failed check is the archive's alert");
    }

    #[test]
    fn synced_recovery_event_is_a_change() {
        use super::ErrLog;
        use crate::msgkind::{Kind, kind_of};
        use serde_json::json;

        // What alpd puts in the state (alp-core's tests hold it to this).
        let events: serde_json::Value =
            serde_json::from_str(include_str!("../tests/data/state-events.json")).unwrap();
        let w = json!({ "events": events });
        let mut log = ErrLog::default();
        let changed = log.sync(&w, 2000, &|k: &str| k.to_string());
        assert!(changed, "sync should report a change");

        // The three important ones; a closed terminal and a disk check are not.
        let keys: Vec<&str> = log
            .lock_alerts()
            .iter()
            .filter_map(|m| m.key.as_deref())
            .collect();
        assert_eq!(keys.len(), 3, "{keys:?}");
        let id = "sv:1000:recovery.replace".to_string();
        let msg = log
            .list
            .iter()
            .find(|m| m.id == id)
            .expect("message not found");
        assert!(
            kind_of(msg) == Kind::Change,
            "kind_of returned {:?}, expected Change",
            kind_of(msg)
        );

        assert!(
            log.lock_alerts().iter().any(|m| m.id == id),
            "message should be in lock_alerts after sync"
        );

        log.clear(3000);
        assert!(
            log.window_rows().iter().any(|m| m.id == id),
            "message should remain in window_rows after clear"
        );
        assert!(
            log.lock_alerts().iter().any(|m| m.id == id),
            "message should remain in lock_alerts after clear"
        );

        assert!(
            log.kind_dot() == Some(Kind::Change),
            "kind_dot should be Some(Change)"
        );

        // Closing takes the others away, never this one: it goes when alpd
        // stops telling it.
        let has = |log: &ErrLog| {
            log.lock_alerts().iter().any(|m| m.id == id)
                && log.window_rows().iter().any(|m| m.id == id)
        };
        assert!(!log.dismiss(&id));
        assert!(has(&log));
        assert!(log.dismiss("sv:1001:encryption.on"));
        assert_eq!(log.lock_alerts().len(), 2);
        log.sync(&json!({ "events": [] }), 4000, &|k: &str| k.to_string());
        assert!(!has(&log));
    }
}
