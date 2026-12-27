// SPDX-License-Identifier: AGPL-3.0-or-later
//! The 0.3 Home screen (plan 0.3 S13, demo 0.28 "home"): a status banner,
//! four tiles (Gallery, Files, Phones, the ALP-Archive) and a "System
//! information" row (System, Network, Disks).
//!
//! Pure model, no GTK: everything comes from alpd's state answer, the same
//! wire fields as [`crate::model::home::Tiles`]. A tile shows only figures
//! alpd sends (0.2.89 rule: Home never shows a figure it does not have), so
//! the demo's CPU load, network speed, system disk use and the little
//! history lines show only when a reading exists ([`Local`]: what the
//! screen measures itself); otherwise their line is left out.
//!
//! Texts are keys in `ui/live/i18n/en.json` with `{name}` values, filled by
//! [`Line::text`]; numbers use [`crate::model::home::number`] and `size`.

use serde_json::Value;

use crate::i18n::Texts;
use crate::model::gallery::{Why, why_not};
use crate::model::home::{self, Tiles};
use crate::model::setup::locked_files;

/// One line of a tile: a text key and the values for its `{name}` parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub key: &'static str,
    pub values: Vec<(&'static str, String)>,
    /// alpd's own words, shown as they are (instead of `key`).
    pub words: Option<String>,
}

impl Line {
    pub(crate) fn key(key: &'static str) -> Self {
        Line {
            key,
            values: Vec::new(),
            words: None,
        }
    }

    pub(crate) fn with(key: &'static str, values: &[(&'static str, String)]) -> Self {
        Line {
            key,
            values: values.to_vec(),
            words: None,
        }
    }

    pub(crate) fn words(s: String) -> Self {
        Line {
            key: "",
            values: Vec::new(),
            words: Some(s),
        }
    }

    /// The line in the person's language.
    pub fn text(&self, t: &Texts) -> String {
        if let Some(w) = &self.words {
            return w.clone();
        }
        let v: Vec<(&str, &str)> = self.values.iter().map(|(k, v)| (*k, v.as_str())).collect();
        t.fill(self.key, &v)
    }
}

/// A small coloured label on a tile (demo chips: green, amber, lime, blue).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chip {
    /// Green "OK".
    Ok,
    /// Amber "Disk disconnected".
    Disconnected,
    /// Blue, closed padlock: "Encrypted".
    Encrypted,
    /// Lime, open padlock: "Not encrypted".
    NotEncrypted,
    /// Grey: "Can't check right now" (the disk is away).
    CannotCheck,
}

impl Chip {
    pub fn key(self) -> &'static str {
        match self {
            Chip::Ok => "home3.chip.ok",
            Chip::Disconnected => "home3.chip.gone",
            Chip::Encrypted => "home3.chip.encrypted",
            Chip::NotEncrypted => "home3.chip.open",
            Chip::CannotCheck => "home3.chip.cannot",
        }
    }
}

/// What pressing a tile or its button does. The screen maps these to its
/// pages; Settings tabs use the ids of [`crate::settings_tabs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Go {
    /// Open the gallery window.
    Gallery,
    /// Restart the photo service (`immich/restart`).
    RestartGallery,
    /// Bring the old gallery back, yes or no (ADR 0025).
    AskGallery,
    /// Save the photo service's log to the USB stick.
    SaveLog,
    /// The Files page.
    Files,
    /// Connect a phone (the pairing page).
    AddPhone,
    /// A Settings tab, by its id.
    Settings(&'static str),
}

/// The banner at the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Banner {
    /// "Needs a look" (amber, warning sign) instead of "All good".
    pub attention: bool,
    /// The sign beside it, when it needs a look.
    pub icon: &'static str,
    pub title: Line,
    pub sub: Line,
}

/// The gallery tile's state (demo: ready, starting, slow, failed; "later"
/// when no disk was chosen yet, then it becomes the Backup Disk tile).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GalleryState {
    Ready,
    Starting,
    /// The person must say whether the old gallery comes back.
    Ask,
    /// Starting for longer than alpd allows (`immich.stuck`).
    Slow,
    Failed,
    /// No archive yet: setup was finished with "Later".
    NoDisk,
}

/// One tile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    pub title: Line,
    pub lines: Vec<Line>,
    pub chips: Vec<Chip>,
    /// A progress bar (0..=100), when there is a real figure for it.
    pub bar: Option<u8>,
    /// A spinner before the first line (gallery starting).
    pub spinner: bool,
    /// Pressing the tile itself.
    pub go: Option<Go>,
    /// Buttons: (text key, what it does, main button).
    pub buttons: Vec<(&'static str, Go, bool)>,
    /// The tile's colour as the demo has it: `ok` green, `warn` amber,
    /// `files` pink, `phones` blue, `system` blue, `network` teal.
    pub tone: &'static str,
}

impl Tile {
    fn new(title: Line, tone: &'static str) -> Self {
        Tile {
            title,
            lines: Vec::new(),
            chips: Vec::new(),
            bar: None,
            spinner: false,
            go: None,
            buttons: Vec::new(),
            tone,
        }
    }
}

/// The "System" tile's figures (`None`: not measured).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SystemTile {
    pub temperature_c: Option<i64>,
    pub cpu_percent: Option<u8>,
}

/// What the screen measures itself (the lock screen's activity panel
/// reads the same counters through [`crate::meter`]); `None` when it has
/// no reading yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Local {
    /// Network traffic, both ways, in bytes a second.
    pub net_bytes_per_sec: Option<u64>,
    /// Processor load, 0..=100.
    pub cpu_percent: Option<u8>,
}

/// The whole Home screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeView {
    pub banner: Banner,
    /// "Finish connecting your phone so your photos back up by themselves."
    /// with Set up and a close button (no phone yet, not dismissed).
    pub phone_banner: bool,
    pub gallery_state: GalleryState,
    /// Gallery (or Backup Disk), Files, Phones, the ALP-Archive.
    pub tiles: [Tile; 4],
    pub system: SystemTile,
    /// System, Network, Disks.
    pub info: [Tile; 3],
}

/// The key the phone banner's close button saves in `prefs.home_hide`
/// (through [`crate::set::home_hide_after`]).
pub const PHONE_BANNER: &str = "phone_banner";

/// The gallery's state from alpd's answer.
pub fn gallery_state(w: &Value) -> GalleryState {
    // Only when alpd says so: an answer without it is no news of the disk.
    if w["archive"]["state"] == "none" && w["setup"]["finished"].as_bool() == Some(true) {
        return GalleryState::NoDisk;
    }
    let i = &w["immich"];
    match i["state"].as_str() {
        Some("ready") if crate::model::gallery::url(w).is_some() => GalleryState::Ready,
        Some("failed") => GalleryState::Failed,
        _ if i["restore_ask"].as_bool() == Some(true) => GalleryState::Ask,
        _ if i["stuck"].as_bool() == Some(true) => GalleryState::Slow,
        _ => GalleryState::Starting,
    }
}

/// The archive's disk (or one of a two-disk copy's) is not connected.
pub(crate) fn disk_gone(w: &Value) -> bool {
    let ar = &w["archive"];
    ar["missing_disks"]
        .as_array()
        .is_some_and(|a| !a.is_empty())
        || ar["state"].as_str() == Some("missing")
        // Back, but the archive is not opened again yet.
        || ar["error"]["code"].as_str() == Some("archive.disk_away")
}

pub(crate) fn banner(w: &Value, g: GalleryState) -> Banner {
    let mut icon = crate::model::ATTENTION_ICON;
    let sub = if g == GalleryState::NoDisk {
        Some(Line::key("home3.sub.later"))
    } else if let Some(old) = w["archive"]["replaces"]
        .as_str()
        .filter(|_| crate::awaiting::REPLACE_DISK)
    {
        // ALP-STO-001 with something to do about it: where to go.
        Some(Line::with("home3.sub.replace", &[("old", old.into())]))
    } else if disk_gone(w) {
        Some(Line::key("home3.sub.gone"))
    } else if g == GalleryState::Failed {
        Some(Line::key("home3.sub.gallery"))
    } else if g == GalleryState::Ask {
        Some(Line::key("home3.gallery.ask"))
    } else {
        // Anything else alpd counts as needing the person: its own words.
        let level = w["status"]["level"].as_str().unwrap_or("ok");
        if matches!(level, "action" | "now" | "critical") {
            icon = crate::model::attention_icon(w);
            Some(
                w["status"]["message"]
                    .as_str()
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
                    .map_or_else(|| Line::key("home.see.errors"), |m| Line::words(m.into())),
            )
        } else if crate::search_view::failed(w) {
            // What and since when: smart search's own entry below.
            Some(Line::words(String::new()))
        } else {
            None
        }
    };
    match sub {
        Some(sub) => Banner {
            attention: true,
            icon,
            title: Line::key("home3.title.look"),
            sub,
        },
        None => Banner {
            attention: false,
            icon,
            title: Line::key("home3.title.ok"),
            sub: Line::key("home.sub.ok"),
        },
    }
}

fn gallery_tile(w: &Value, g: GalleryState) -> Tile {
    if g == GalleryState::NoDisk {
        let mut t = Tile::new(Line::key("home3.backup.title"), "ok");
        t.lines.push(Line::key("home3.sub.later"));
        t.buttons
            .push(("home.settings", Go::Settings("disk"), true));
        t.go = Some(Go::Settings("disk"));
        return t;
    }
    let mut t = Tile::new(Line::key("home3.gallery.title"), "ok");
    match g {
        GalleryState::Ready => {
            t.lines.push(Line::key("home3.gallery.ready"));
            t.buttons.push(("home3.gallery.open", Go::Gallery, true));
            t.go = Some(Go::Gallery);
        }
        GalleryState::Starting => {
            t.spinner = true;
            t.lines.push(match why_not(w) {
                Why::Words(s) => Line::words(s),
                Why::Key(_) => Line::key("home3.gallery.starting"),
            });
            t.lines.push(Line::key("home3.gallery.first"));
        }
        GalleryState::Ask => {
            t.tone = "warn";
            t.lines.push(Line::key("home3.gallery.ask"));
            t.buttons
                .push(("home3.gallery.ask.do", Go::AskGallery, true));
            t.go = Some(Go::AskGallery);
        }
        GalleryState::Slow => {
            t.lines.push(Line::key("home3.gallery.slow"));
            t.buttons
                .push(("home3.gallery.restart", Go::RestartGallery, true));
            t.buttons.push(("home3.gallery.log", Go::SaveLog, false));
        }
        GalleryState::Failed => {
            t.tone = "warn";
            t.lines.push(Line::key("home3.sub.gallery"));
            t.buttons
                .push(("home3.gallery.restart", Go::RestartGallery, true));
            t.buttons.push(("home3.gallery.log", Go::SaveLog, false));
        }
        GalleryState::NoDisk => {}
    }
    t
}

fn files_tile() -> Tile {
    let mut t = Tile::new(Line::key("home3.files.title"), "files");
    t.lines.push(Line::key("home3.files.d"));
    t.buttons.push(("home3.files.open", Go::Files, true));
    t.go = Some(Go::Files);
    t
}

/// Seconds since 1970 for an RFC 3339 time in UTC (`Z` or `+00:00`, as
/// alpd writes them); `None` for anything else.
pub fn utc_seconds(s: &str) -> Option<u64> {
    let s = s.trim();
    let body = s.strip_suffix('Z').or_else(|| s.strip_suffix("+00:00"))?;
    let (date, time) = body.split_once('T')?;
    let mut d = date.split('-').map(str::parse::<i64>);
    let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let time = match time.split_once('.') {
        Some((t, f)) if !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()) => t,
        Some(_) => return None,
        None => time,
    };
    let mut t = time.split(':').map(str::parse::<i64>);
    let (h, min, sec) = (t.next()?.ok()?, t.next()?.ok()?, t.next()?.ok()?);
    let last = match m {
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if d.next().is_some()
        || t.next().is_some()
        || !(1970..=9999).contains(&y)
        || !(1..=12).contains(&m)
        || !(1..=last).contains(&day)
        || !(0..24).contains(&h)
        || !(0..60).contains(&min)
        || !(0..61).contains(&sec)
    {
        return None;
    }
    // Days from 1970-01-01 (H. Hinnant's days_from_civil).
    let yy = if m <= 2 { y - 1 } else { y };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + h * 3600 + min * 60 + sec).ok()
}

/// "Last backup just now", "... 5 minutes ago", "... 2 hours ago",
/// "... 3 days ago" for a backup at `then`.
pub fn last_backup_line(then: u64, now: u64) -> Line {
    let d = now.saturating_sub(then);
    let (one, many, n) = if d < 60 {
        return Line::key("home3.last.now");
    } else if d < 3600 {
        ("home3.last.minute", "home3.last.minutes", d / 60)
    } else if d < 86_400 {
        ("home3.last.hour", "home3.last.hours", d / 3600)
    } else {
        ("home3.last.day", "home3.last.days", d / 86_400)
    };
    Line::with(if n == 1 { one } else { many }, &[("n", n.to_string())])
}

/// When a photo from a phone last arrived (`phone.last_upload`). When a
/// phone was last seen says nothing about its photos (QA U01).
pub(crate) fn last_backup(w: &Value) -> Option<u64> {
    w["phone"]["last_upload"].as_str().and_then(utc_seconds)
}

fn phones_tile(w: &Value, tiles: &Tiles, now: u64) -> Tile {
    let mut t = Tile::new(Line::key("home3.phones.title"), "phones");
    t.go = Some(Go::Settings("phones"));
    if tiles.phones == 0 && tiles.checking {
        t.lines.push(Line::key("home3.checking"));
        return t;
    }
    if tiles.phones == 0 {
        t.lines.push(Line::key("home3.phones.none"));
        t.buttons.push(("home3.phones.add", Go::AddPhone, false));
        return t;
    }
    t.lines.push(Line::with(
        if tiles.phones == 1 {
            "home3.phones.one"
        } else {
            "home3.phones.many"
        },
        &[("n", tiles.phones.to_string())],
    ));
    if !tiles.pair_again.is_empty() {
        let names = home::names_line(&tiles.pair_again, 2);
        t.lines
            .push(Line::with("home.phones.again", &[("names", names)]));
        t.tone = "warn";
    } else {
        t.lines.push(last_backup(w).map_or_else(
            || Line::key("home3.last.none"),
            |then| last_backup_line(then, now),
        ));
    }
    t
}

fn archive_tile(w: &Value, tiles: &Tiles) -> Tile {
    let gone = disk_gone(w);
    let mut t = Tile::new(
        // By its own name, as the demo has it (the key also picks the
        // tile's icon).
        Line {
            words: crate::about_view::archive_name(w),
            ..Line::key("home3.archive.title")
        },
        if gone { "warn" } else { "ok" },
    );
    t.go = Some(Go::Settings("disk"));
    t.lines.push(if tiles.checking {
        Line::key("home3.checking")
    } else {
        Line::with("home3.archive.kept", &[("n", home::number(tiles.photos))])
    });
    if tiles.free_bytes > 0 && !gone {
        t.lines.push(Line::with(
            "home3.archive.room",
            &[
                ("size", home::size(tiles.free_bytes)),
                ("n", home::room_photos(tiles.free_bytes)),
            ],
        ));
    }
    if gone {
        t.chips.push(Chip::Disconnected);
        t.chips.push(Chip::CannotCheck);
    } else {
        // "OK" only when alpd says so; a warning shows in the banner.
        if tiles.health == "ok" {
            t.chips.push(Chip::Ok);
        }
        t.chips.push(if locked_files(w) {
            Chip::Encrypted
        } else {
            Chip::NotEncrypted
        });
    }
    t
}

fn system_tile(sys: &SystemTile, health: &str) -> Tile {
    let mut t = Tile::new(Line::key("home3.system.title"), "system");
    t.go = Some(Go::Settings("about"));
    if let Some(c) = sys.temperature_c {
        t.lines
            .push(Line::with("home3.system.temp", &[("n", c.to_string())]));
    }
    if let Some(p) = sys.cpu_percent {
        t.lines
            .push(Line::with("home3.system.cpu", &[("n", p.to_string())]));
    }
    if t.lines.is_empty() {
        t.lines.push(Line::key("home3.system.running"));
    }
    // The disk the archive is on; a disk that needs a look has its own
    // words in the banner.
    if health == "ok" {
        t.lines.push(Line::key("home3.system.disk"));
    }
    t
}

fn network_tile(w: &Value, speed: Option<u64>) -> Tile {
    let n = &w["network"];
    let mut t = Tile::new(Line::key("home3.network.title"), "network");
    t.go = Some(Go::Settings("network"));
    let address = n["address"].as_str().filter(|a| !a.is_empty());
    let Some(address) = address else {
        t.tone = "warn";
        t.lines.push(Line::key("home3.network.off"));
        return t;
    };
    // The port that holds the main address says cable or Wi-Fi.
    let port = n["ports"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["address"].as_str() == Some(address)));
    let wifi = port.is_some_and(|p| p["kind"].as_str() == Some("wifi"));
    let ssid = port
        .and_then(|p| p["ssid"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    t.lines.push(match (wifi, ssid) {
        (true, Some(s)) => Line::with("home3.network.wifi_on", &[("name", s.to_string())]),
        (true, None) => Line::key("home3.network.wifi"),
        (false, _) => Line::key("home3.network.cable"),
    });
    if let Some(bps) = speed {
        t.lines.push(Line::with(
            "home3.network.speed",
            &[("speed", crate::meter::speed(bps))],
        ));
    }
    t.lines.push(Line::with(
        "home3.network.ip",
        &[("ip", address.to_string())],
    ));
    t
}

fn disks_tile(w: &Value, tiles: &Tiles) -> Tile {
    let ar = &w["archive"];
    let mut t = Tile::new(Line::key("home3.disks.title"), "ok");
    t.go = Some(Go::Settings("disks"));
    let size = ar["size_bytes"].as_u64().unwrap_or(0);
    let free = tiles.free_bytes.min(size);
    if disk_gone(w) {
        t.tone = "warn";
        t.lines.push(Line::key("home3.sub.gone"));
    } else if size > 0 {
        let used = size - free;
        let pct = home::percent(used, size);
        t.lines.push(Line::with(
            "home3.disks.photos",
            &[("name", tiles.place.clone().unwrap_or_default())],
        ));
        t.lines.push(Line::with(
            "home3.disks.used",
            &[
                ("used", home::size(used)),
                ("size", home::size(size)),
                ("pct", pct.to_string()),
            ],
        ));
        t.bar = Some(pct);
        if pct >= 90 {
            t.tone = "warn";
        }
    } else {
        t.lines.push(Line::key("home.room.unknown"));
    }
    t
}

/// Build the Home screen from alpd's state answer at `now` (seconds since
/// 1970, UTC), with what the screen measured itself.
pub fn home_view(w: &Value, now: u64, local: Local) -> HomeView {
    let tiles = Tiles::from_state(w);
    let g = gallery_state(w);
    let system = SystemTile {
        temperature_c: tiles.temperature_c,
        cpu_percent: local.cpu_percent.filter(|p| *p <= 100),
    };
    let hidden = crate::set::home_hidden(w);
    HomeView {
        banner: banner(w, g),
        phone_banner: tiles.phones == 0
            && !tiles.checking
            && g != GalleryState::NoDisk
            && !hidden.iter().any(|h| h == PHONE_BANNER),
        gallery_state: g,
        tiles: [
            gallery_tile(w, g),
            files_tile(),
            phones_tile(w, &tiles, now),
            archive_tile(w, &tiles),
        ],
        info: [
            system_tile(&system, if disk_gone(w) { "" } else { &tiles.health }),
            network_tile(w, local.net_bytes_per_sec),
            disks_tile(w, &tiles),
        ],
        system,
    }
}

/// Every text key this module can show (checked against en.json in the
/// tests).
pub const KEYS: &[&str] = &[
    "home3.title.ok",
    "home3.title.look",
    "home.sub.ok",
    "home.see.errors",
    "home3.sub.later",
    "home3.sub.gone",
    "home3.sub.gallery",
    "home3.phone_banner",
    "home3.phone_banner.do",
    "home3.backup.title",
    "home.settings",
    "home3.gallery.title",
    "home3.gallery.ready",
    "home3.gallery.open",
    "home3.gallery.starting",
    "home3.gallery.first",
    "home3.gallery.ask",
    "home3.gallery.ask.do",
    "home3.gallery.slow",
    "home3.gallery.restart",
    "home3.gallery.log",
    "home3.files.title",
    "home3.files.d",
    "home3.files.open",
    "home3.phones.title",
    "home3.phones.none",
    "home3.phones.add",
    "home3.phones.one",
    "home3.phones.many",
    "home3.last.none",
    "home3.checking",
    "home3.last.now",
    "home3.last.minute",
    "home3.last.minutes",
    "home3.last.hour",
    "home3.last.hours",
    "home3.last.day",
    "home3.last.days",
    "home3.archive.title",
    "home3.archive.kept",
    "home3.archive.room",
    "home3.chip.ok",
    "home3.chip.gone",
    "home3.chip.encrypted",
    "home3.chip.open",
    "home3.chip.cannot",
    "home3.system.title",
    "home3.system.temp",
    "home3.system.cpu",
    "home3.system.running",
    "home3.system.disk",
    "home3.network.title",
    "home3.network.off",
    "home3.network.wifi_on",
    "home3.network.wifi",
    "home3.network.cable",
    "home3.network.speed",
    "home3.network.ip",
    "home3.disks.title",
    "home3.disks.photos",
    "home3.disks.used",
    "home.room.unknown",
    "home3.info",
    "home3.lock",
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: u64 = 1_766_361_600; // 2025-12-22T00:00:00Z

    #[test]
    fn a_broken_disk_sends_the_person_to_backup_disk() {
        let w = json!({"archive": {"state": "open", "missing_disks": ["Old disk"],
                                   "replaces": "Old disk"}});
        let b = banner(&w, GalleryState::Ready);
        if !crate::awaiting::REPLACE_DISK {
            assert_eq!(b.sub.key, "home3.sub.gone");
            return;
        }
        assert_eq!(b.sub.key, "home3.sub.replace");
        let t = texts();
        let line = t.fill(b.sub.key, &[("old", &b.sub.values[0].1)]);
        assert!(
            line.contains("Old disk") && line.contains("Settings > Backup Disk"),
            "{line}"
        );
    }

    fn texts() -> Texts {
        Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap()
    }

    fn good() -> Value {
        json!({
            "setup": {"finished": true},
            "status": {"level": "ok"},
            "archive": {"state": "open", "health": "ok", "space": "ok", "encrypted": false,
                        "size_bytes": 1_000_000_000_000u64, "free_bytes": 620_000_000_000u64,
                        "place": {"label": "Toshiba Canvio", "name": "sdb1"}, "missing_disks": []},
            "immich": {"state": "ready", "gallery_url": "http://127.0.0.1:8412/"},
            "phone": {"phones": 1, "photos": 3800, "last_upload": "2025-12-21T22:00:00Z",
                      "devices": [{"name": "Pixel", "last_seen": "2025-12-21T23:30:00Z"}]},
            "network": {"online": true, "address": "192.168.1.23",
                        "ports": [{"name": "wlan0", "kind": "wifi", "address": "192.168.1.23", "ssid": "Home"}]},
            "system": {"temperature_c": 41.2}
        })
    }

    #[test]
    fn every_key_exists_in_the_english_texts() {
        let t = texts();
        for k in KEYS {
            assert!(t.get(k).is_some(), "missing text {k}");
        }
    }

    #[test]
    fn a_working_archive_says_all_good_with_its_figures() {
        let t = texts();
        let h = home_view(&good(), NOW, Local::default());
        assert!(!h.banner.attention);
        assert_eq!(h.banner.title.text(&t), "All good");
        assert_eq!(h.gallery_state, GalleryState::Ready);
        assert!(!h.phone_banner);
        let [gallery, files, phones, archive] = &h.tiles;
        assert_eq!(gallery.go, Some(Go::Gallery));
        assert_eq!(files.go, Some(Go::Files));
        assert_eq!(phones.lines[0].text(&t), "1 paired phone");
        assert_eq!(phones.lines[1].text(&t), "Last backup 2 hours ago");
        assert_eq!(archive.lines[0].text(&t), "3,800 photos and videos kept");
        assert_eq!(
            archive.lines[1].text(&t),
            "Room left: 620 GB, about 144,000 photos"
        );
        assert_eq!(archive.chips, [Chip::Ok, Chip::NotEncrypted]);
        let [system, network, disks] = &h.info;
        assert_eq!(system.lines[0].text(&t), "Temperature 41 °C");
        assert_eq!(network.lines[0].text(&t), "Wi-Fi: Home");
        assert_eq!(network.lines[1].text(&t), "IP address: 192.168.1.23");
        let busy = Local {
            net_bytes_per_sec: Some(38_000_000),
            cpu_percent: Some(6),
        };
        let h2 = home_view(&good(), NOW, busy);
        assert_eq!(h2.info[1].lines.len(), 3);
        assert_eq!(h2.info[0].lines[1].text(&t), "CPU 6%");
        assert_eq!(disks.bar, Some(38));
        assert_eq!(disks.lines[0].text(&t), "Toshiba Canvio (photos)");
        assert_eq!(disks.lines[1].text(&t), "380 GB of 1 TB used · 38%");
        assert_eq!(system.lines[1].text(&t), "Disk health: good");
    }

    #[test]
    fn no_figure_is_made_up() {
        // Nothing about CPU, speed or the system disk on the wire: no line.
        let h = home_view(&good(), NOW, Local::default());
        assert_eq!(h.system.cpu_percent, None);
        assert_eq!(h.info[0].lines.len(), 2);
        // No room figure: no "Room left" line and no bar.
        let mut w = good();
        w["archive"]["free_bytes"] = 0.into();
        w["archive"]["size_bytes"] = 0.into();
        let h = home_view(&w, NOW, Local::default());
        assert_eq!(h.tiles[3].lines.len(), 1);
        assert_eq!(h.info[2].bar, None);
        assert_eq!(h.info[2].lines[0].key, "home.room.unknown");
    }

    #[test]
    fn a_phone_to_pair_again_is_named_in_its_tile() {
        let mut w = good();
        w["pairing"]["devices"] = json!([{"name": "Pixel", "pair_again": "soon"}]);
        let phones = &home_view(&w, NOW, Local::default()).tiles[2];
        assert_eq!(phones.lines[1].text(&texts()), "Pair again: Pixel");
        assert_eq!(phones.tone, "warn");
    }

    #[test]
    fn a_missing_disk_needs_a_look() {
        let mut w = good();
        w["archive"]["missing_disks"] = json!(["Toshiba Canvio"]);
        let h = home_view(&w, NOW, Local::default());
        assert!(h.banner.attention);
        assert_eq!(h.banner.sub.key, "home3.sub.gone");
        assert_eq!(h.tiles[3].chips, [Chip::Disconnected, Chip::CannotCheck]);
        assert_eq!(h.tiles[3].tone, "warn");
        assert_eq!(h.info[2].bar, None);
    }

    #[test]
    fn the_gallery_tile_follows_the_photo_service() {
        let mut w = good();
        w["immich"] = json!({"state": "starting"});
        let h = home_view(&w, NOW, Local::default());
        assert_eq!(h.gallery_state, GalleryState::Starting);
        assert!(h.tiles[0].spinner && h.tiles[0].buttons.is_empty());
        assert!(!h.banner.attention);

        // Never a spinner nobody ends: phones wait for this answer.
        w["immich"] = json!({"state": "starting", "restoring": true, "restore_ask": true});
        let h = home_view(&w, NOW, Local::default());
        assert_eq!(h.gallery_state, GalleryState::Ask);
        assert_eq!(h.tiles[0].buttons[0].1, Go::AskGallery);
        assert!(!h.tiles[0].spinner && h.banner.attention);

        w["immich"] = json!({"state": "starting", "stuck": true});
        let h = home_view(&w, NOW, Local::default());
        assert_eq!(h.gallery_state, GalleryState::Slow);
        assert_eq!(h.tiles[0].buttons[0].1, Go::RestartGallery);

        w["immich"] = json!({"state": "failed", "stuck": true});
        let h = home_view(&w, NOW, Local::default());
        assert_eq!(h.gallery_state, GalleryState::Failed);
        assert!(h.banner.attention);
        assert_eq!(h.banner.sub.key, "home3.sub.gallery");

        // "ready" without a gallery address on the gallery origin is not
        // ready (model::gallery::url).
        w["immich"] = json!({"state": "ready", "gallery_url": "http://evil/"});
        assert_eq!(gallery_state(&w), GalleryState::Starting);
    }

    #[test]
    fn later_turns_the_gallery_into_the_backup_disk_tile() {
        let w = json!({"setup": {"finished": true}, "archive": {"state": "none"}});
        let h = home_view(&w, NOW, Local::default());
        assert_eq!(h.gallery_state, GalleryState::NoDisk);
        assert_eq!(h.tiles[0].title.key, "home3.backup.title");
        assert_eq!(h.tiles[0].go, Some(Go::Settings("disk")));
        assert!(h.banner.attention);
        assert_eq!(h.banner.sub.key, "home3.sub.later");
        assert!(!h.phone_banner, "no phone banner without an archive");
    }

    #[test]
    fn alpds_own_alert_words_reach_the_banner() {
        let mut w = good();
        w["status"] = json!({"level": "action", "message": "The disk is nearly full."});
        let h = home_view(&w, NOW, Local::default());
        assert!(h.banner.attention);
        assert_eq!(
            h.banner.sub.words.as_deref(),
            Some("The disk is nearly full.")
        );
        assert_eq!(h.banner.icon, crate::model::ATTENTION_ICON);
        // A failed smart search never stands in front of it.
        w["search"] = json!({"available": true, "on": true, "phase": "failed"});
        let h = home_view(&w, NOW, Local::default());
        assert_eq!(
            h.banner.sub.words.as_deref(),
            Some("The disk is nearly full.")
        );
        // Too hot has its own sign, unless the banner says something else.
        w["status"] = json!({"level": "now", "key": "system.too_hot", "message": "Hot."});
        let hot = home_view(&w, NOW, Local::default());
        assert_eq!(hot.banner.icon, crate::model::HEAT_ICON);
        assert!(crate::icons::known("hazardheat").is_some());
        let mut gone = w.clone();
        gone["archive"]["state"] = json!("missing");
        let gone = home_view(&gone, NOW, Local::default());
        assert_eq!(gone.banner.icon, crate::model::ATTENTION_ICON);
        w["status"] = json!({"level": "now", "message": "  "});
        assert_eq!(
            home_view(&w, NOW, Local::default()).banner.sub.key,
            "home.see.errors"
        );
        w["status"] = json!({"level": "note", "message": "fyi"});
        assert!(home_view(&w, NOW, Local::default()).banner.attention);
        w["search"] = Value::Null;
        assert!(!home_view(&w, NOW, Local::default()).banner.attention);
    }

    #[test]
    fn a_phone_that_was_seen_is_not_a_backup() {
        let t = texts();
        let mut w = good();
        w["phone"]["last_upload"] = Value::Null;
        let h = home_view(&w, NOW, Local::default());
        assert_eq!(h.tiles[2].lines[1].text(&t), "No new backup seen yet");
    }

    #[test]
    fn a_photo_service_that_starts_is_not_an_empty_library() {
        let t = texts();
        let mut w = good();
        w["immich"] = json!({"state": "starting"});
        w["phone"] = json!({"phones": 0, "photos": null, "devices": []});
        let h = home_view(&w, NOW, Local::default());
        assert!(!h.phone_banner);
        assert_eq!(h.tiles[2].lines[0].text(&t), "Checking your library...");
        assert!(h.tiles[2].buttons.is_empty());
        assert_eq!(h.tiles[3].lines[0].text(&t), "Checking your library...");
    }

    #[test]
    fn no_phone_shows_the_banner_until_dismissed() {
        let mut w = good();
        w["phone"] = json!({"phones": 0, "photos": 0});
        let h = home_view(&w, NOW, Local::default());
        assert!(h.phone_banner);
        assert_eq!(h.tiles[2].buttons[0].1, Go::AddPhone);
        w["prefs"] = json!({"home_hide": [PHONE_BANNER]});
        assert!(!home_view(&w, NOW, Local::default()).phone_banner);
    }

    #[test]
    fn encrypted_archives_show_the_closed_padlock() {
        let mut w = good();
        w["archive"]["encrypted"] = true.into();
        assert_eq!(
            home_view(&w, NOW, Local::default()).tiles[3].chips,
            [Chip::Ok, Chip::Encrypted]
        );
        w["archive"]["health"] = "warn".into();
        assert_eq!(
            home_view(&w, NOW, Local::default()).tiles[3].chips,
            [Chip::Encrypted]
        );
    }

    #[test]
    fn network_says_cable_or_wifi_or_offline() {
        let t = texts();
        let mut w = good();
        w["network"] = json!({"address": "10.0.0.5",
            "ports": [{"kind": "wired", "address": "10.0.0.5"}, {"kind": "wifi", "address": null}]});
        assert_eq!(
            home_view(&w, NOW, Local::default()).info[1].lines[0].text(&t),
            "Cable"
        );
        w["network"] = json!({"address": null, "online": false});
        let n = &home_view(&w, NOW, Local::default()).info[1];
        assert_eq!(n.lines[0].key, "home3.network.off");
        assert_eq!(n.tone, "warn");
    }

    #[test]
    fn times_and_ages() {
        assert_eq!(utc_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(utc_seconds("2000-03-01T00:00:00Z"), Some(951_868_800));
        assert_eq!(utc_seconds("2025-12-22T00:00:00+00:00"), Some(NOW));
        assert_eq!(utc_seconds("2025-12-22T00:00:00.123Z"), Some(NOW));
        for bad in [
            "",
            "2025-12-22",
            "2025-12-22T00:00:00+02:00",
            "2025-13-01T00:00:00Z",
            "x-y-zTa:b:cZ",
        ] {
            assert_eq!(utc_seconds(bad), None, "{bad}");
        }
        let t = texts();
        let at = |then| last_backup_line(then, NOW).text(&t);
        assert_eq!(at(NOW), "Last backup just now");
        assert_eq!(at(NOW - 60), "Last backup 1 minute ago");
        assert_eq!(at(NOW - 7200), "Last backup 2 hours ago");
        assert_eq!(at(NOW - 3 * 86_400), "Last backup 3 days ago");
        // A clock that went back never says "-5 minutes".
        assert_eq!(last_backup_line(NOW + 500, NOW).key, "home3.last.now");
    }

    #[test]
    fn odd_answers_never_panic() {
        for w in [
            json!(null),
            json!({}),
            json!([]),
            json!({"archive": 5, "phone": "x", "network": []}),
        ] {
            let h = home_view(&w, NOW, Local::default());
            assert_eq!(h.tiles.len(), 4);
        }
    }
}
