// SPDX-License-Identifier: AGPL-3.0-or-later
//! Console preferences (T56): a few plain settings kept on the stick, next
//! to `setup-done`, because the lock screen needs the scale before anything
//! is unlocked. Not secret. Only listed values are taken, both from the API
//! and when the file is read back (a hand-edited file can only choose a
//! listed value). Start over removes the file.

use std::fs;
use std::io::Write;
use std::path::Path;

use serde_json::{Value, json};

/// Where the preferences are kept (the stick's plain state).
pub const PATH: &str = "/var/lib/alp/live/prefs.json";

/// The steps the automatic UI scale is taken from, in percent. It never goes
/// above the last one: larger is a person's choice.
pub const SCALES: [u16; 7] = [50, 75, 100, 125, 150, 175, 200];

/// What a person may choose, in whole percent (owner, 2026-12-27).
pub const SCALE_CHOICE: std::ops::RangeInclusive<u16> = 25..=300;

/// So many screens keep their own scale; the one chosen longest ago goes.
const SCREENS: usize = 16;

/// "Lock after" choices in seconds (no "never": Security, 2026-11-08).
pub const IDLE_LOCKS: [u32; 4] = [60, 300, 900, 1800];
pub const IDLE_LOCK_DEFAULT: u32 = 300;

/// "Turn the screen off after" choices in seconds; 0: never (demo 0.28,
/// Settings > Power; ADR 0059).
pub const SCREEN_OFFS: [u32; 4] = [300, 600, 1800, 0];
pub const SCREEN_OFF_DEFAULT: u32 = 300;

/// The home screen backgrounds. Only names of images shipped in the image,
/// never a URL (review, T56).
pub const BACKGROUNDS: [&str; 1] = ["blue"];

/// The colour of buttons and switches (demo 0.28 Display).
pub const ACCENTS: [&str; 7] = ["pine", "blue", "green", "violet", "pink", "teal", "grey"];

/// What Home and the lock screen stand on: the landscape (demo 0.70), or one
/// colour. The screen knows how each looks in dark and in light.
pub const PAPERS: [&str; 6] = ["landscape", "sky", "lavender", "mint", "rose", "slate"];

/// The look of demo 0.70 is the second one. Settings kept by an earlier
/// version say nothing of it: there the old defaults become the new ones,
/// and any other choice stays (who chose exactly an old default gets the new
/// one too, once; ADR 0102).
const LOOK: u64 = 2;
const LOOK_1: [(&str, &str); 3] = [
    ("accent", "blue"),
    ("home_color", "sky"),
    ("lock_color", "lavender"),
];

/// Does Home show the panel of running work when nobody chose (ADR 0061)?
/// On in 0.3; the owner turns it off later, and this is the one place.
pub const WORK_PANEL_DEFAULT: bool = true;

/// The information items that can stand on Home or at the bottom of the
/// status window (demo 0.36, Settings > Display).
pub const INFO_ITEMS: [&str; 3] = ["system", "network", "disks"];

/// A screen mode: pixels and refresh rate in millihertz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub refresh_mhz: u32,
}

impl Mode {
    /// Sane bounds for a mode read back from the file.
    fn sane(self) -> bool {
        (320..=16384).contains(&self.width)
            && (200..=16384).contains(&self.height)
            && (1_000..=1_000_000).contains(&self.refresh_mhz)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefs {
    pub natural_scrolling: bool,
    /// Percent chosen for the screen in front ([`Prefs::on_screen`]); None:
    /// automatic.
    pub ui_scale: Option<u16>,
    /// The same for every screen, by its key (`display::Front::key`): the
    /// stick moves between computers, and a size that fits a 4K screen is
    /// far too large on a small one (owner, 2026-12-27).
    pub ui_scales: Vec<(String, u16)>,
    pub home_background: &'static str,
    /// Seconds without use before the console locks, from [`IDLE_LOCKS`].
    pub idle_lock_seconds: u32,
    /// The screen mode the user kept, with the identity hash of the screen
    /// it was kept on (review N-T56-2): applied only on that screen.
    pub mode: Option<(Mode, String)>,
    /// The time zone the screen shows times in (a tz database name such as
    /// "Etc/GMT-2"); None: UTC. Only for display: the system clock and
    /// everything stored stay in UTC.
    pub time_zone: Option<String>,
    /// The person said the computer's hardware clock holds local time (a
    /// computer that also runs Windows): until the network sets the clock,
    /// `time_zone`'s offset is taken off at start (`clock::apply_kept`).
    pub clock_local: bool,
    /// The time was set by hand: that many seconds after the hardware clock.
    /// Kept in the file only.
    pub clock_hand: Option<i64>,
    /// What the lock screen leaves out, from [`LOCK_ITEMS`]; alpd then does
    /// not send it to a locked console at all.
    pub lock_hide: Vec<&'static str>,
    /// "Reach my archive away from home" (ADR 0033 §10), off by default.
    /// Set only through `POST tunnel` (which starts or stops the service),
    /// never through `POST prefs`; shown in `state.tunnel`.
    pub remote_access: bool,
    /// The relay address the family set for remote access ("" when none),
    /// kept here too (not secret) so the screen can show it, and the switch
    /// can say what it waits for, while the archive's index is still locked
    /// after a restart. The signed copy in the index stays the one alpd
    /// starts the tunnel with.
    pub remote_relay: String,
    /// The home screen's information notices the person closed, from
    /// [`HOME_NOTES`]. A problem's notice can never be hidden.
    pub home_hide: Vec<&'static str>,
    /// When "Clear" was last pressed on the notifications (seconds since
    /// 1970): older ones stay only in the log (ADR 0035).
    pub notes_cleared_at: Option<u64>,
    /// Scheduled restart (ADR 0053), off by default; its time of day is
    /// in `time_zone`.
    pub reboot: Option<crate::reboot_schedule::Schedule>,
    /// Dark look (the top bar's light/dark switch); off by default, as the
    /// demo (0.70) starts.
    pub ui_dark: bool,
    /// Pictures stand still and pages are simply there.
    pub less_motion: bool,
    /// Seconds without use before the screen turns off, from
    /// [`SCREEN_OFFS`]; 0: never.
    pub screen_off_seconds: u32,
    /// The built-in screen's brightness the person chose, in percent; None:
    /// as the computer starts. Set only through `POST display/brightness`.
    pub brightness: Option<u8>,
    /// The keyboard layouts and the keys that switch them. Set only through
    /// `POST keyboard`, which asks before a layout goes.
    pub keyboard: crate::keyboard::Settings,
    /// The volume in percent and the output the person chose (its id; None:
    /// the system picks). Set only through `POST sound`.
    pub volume: u8,
    pub sound_output: Option<String>,
    /// One of [`ACCENTS`].
    pub accent: &'static str,
    /// Two of [`PAPERS`]; as the demo starts.
    pub home_color: &'static str,
    pub lock_color: &'static str,
    /// The panel of running work on Home; None: nobody chose, so it goes
    /// by [`WORK_PANEL_DEFAULT`], also when a later version changes that.
    pub work_panel: Option<bool>,
    /// The status window on the left of Home (demo 0.36); on by default.
    /// While it is on, the top bar has no notifications bell.
    pub status_window: bool,
    /// The information items from [`INFO_ITEMS`] shown in the status
    /// window instead of on Home.
    pub info_window: Vec<&'static str>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            natural_scrolling: true,
            ui_scale: None,
            ui_scales: Vec::new(),
            home_background: BACKGROUNDS[0],
            idle_lock_seconds: IDLE_LOCK_DEFAULT,
            mode: None,
            time_zone: None,
            clock_local: false,
            clock_hand: None,
            lock_hide: Vec::new(),
            remote_access: false,
            remote_relay: String::new(),
            home_hide: Vec::new(),
            notes_cleared_at: None,
            reboot: None,
            ui_dark: false,
            less_motion: false,
            screen_off_seconds: SCREEN_OFF_DEFAULT,
            brightness: None,
            keyboard: crate::keyboard::Settings::default(),
            volume: crate::sound::VOLUME,
            sound_output: None,
            accent: ACCENTS[0],
            home_color: PAPERS[0],
            lock_color: PAPERS[0],
            work_panel: None,
            status_window: true,
            info_window: Vec::new(),
        }
    }
}

/// The longest relay address kept.
pub const RELAY_MAX: usize = 200;

/// A relay address alpd keeps: `https://` and a host, from a small set of
/// characters (the same set `alp-live-tls` re-checks before signing).
pub fn relay_ok(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("https://") else {
        return false;
    };
    let place = rest.split('/').next().unwrap_or("");
    let (host, port) = match place.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (place, None),
    };
    s.len() <= RELAY_MAX
        && !host.is_empty()
        && port.is_none_or(|p| p.parse::<u16>().is_ok_and(|n| n > 0))
        && !host.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".:/_-".contains(&b))
}

/// What the lock screen can leave out: the phones (names and number), the
/// network's name, the free room, and the backup activity (photo count and
/// the time of the last backup).
pub const LOCK_ITEMS: [&str; 4] = ["phones", "network", "space", "backup"];

/// The home notices that only inform (setup v3, Phase 3): "Connect a
/// phone". No network, no backup disk, no recovery code and the other
/// problems are not listed, so they can never be hidden.
pub const HOME_NOTES: [&str; 1] = ["phone"];

/// A list of names from `allowed`, kept in its order; None when one is not.
fn names_of(v: &Value, allowed: &[&'static str]) -> Option<Vec<&'static str>> {
    let list = v.as_array()?;
    let mut names = Vec::new();
    for x in list {
        let s = x.as_str()?;
        if !allowed.contains(&s) {
            return None;
        }
        names.push(s);
    }
    Some(
        allowed
            .iter()
            .filter(|i| names.contains(*i))
            .copied()
            .collect(),
    )
}

/// `lock_hide` from JSON: a list of [`LOCK_ITEMS`], kept in their order.
fn lock_hide_of(v: &Value) -> Option<Vec<&'static str>> {
    names_of(v, &LOCK_ITEMS)
}

/// `time_zone` from JSON: null is UTC, else a tz database name by its shape
/// (one to three parts of letters, digits, `_`, `+`, `-`; at most 64 bytes).
/// The console's browser knows the zones and refuses a name it does not
/// have. On the server the name is only used to read that zone's offset
/// from tzdata (`clock::zone_offset`, which checks the shape again).
fn time_zone_of(v: &Value) -> Option<Option<String>> {
    if v.is_null() {
        return Some(None);
    }
    let s = v.as_str()?;
    crate::clock::zone_shape(s).then(|| Some(s.to_string()))
}

/// `ui_scale` from JSON: null is automatic, else one of [`SCALE_CHOICE`].
fn scale_of(v: &Value) -> Option<Option<u16>> {
    if v.is_null() {
        return Some(None);
    }
    let f = v.as_f64()? * 100.0;
    SCALE_CHOICE
        .into_iter()
        .find(|s| (f - f64::from(*s)).abs() < 0.01)
        .map(Some)
}

/// The kept scales of the screens; a wrong one is left out.
fn scales_of(v: &Value) -> Vec<(String, u16)> {
    let one = |e: &Value| {
        let key = e["screen"].as_str().filter(|s| s.len() <= 40)?;
        Some((key.to_string(), scale_of(&e["scale"])??))
    };
    let list = v.as_array().map_or(&[][..], Vec::as_slice);
    list.iter().filter_map(one).take(SCREENS).collect()
}

fn idle_lock_of(v: &Value) -> Option<u32> {
    let n = u32::try_from(v.as_u64()?).ok()?;
    IDLE_LOCKS.contains(&n).then_some(n)
}

fn screen_off_of(v: &Value) -> Option<u32> {
    let n = u32::try_from(v.as_u64()?).ok()?;
    SCREEN_OFFS.contains(&n).then_some(n)
}

fn background_of(v: &Value) -> Option<&'static str> {
    one_of(v, &BACKGROUNDS)
}

/// A name from `allowed`.
fn one_of(v: &Value, allowed: &[&'static str]) -> Option<&'static str> {
    let s = v.as_str()?;
    allowed.iter().find(|a| **a == s).copied()
}

/// An old default of [`LOOK_1`] in settings that an earlier version kept.
fn old_look(kept: &Value, key: &str, v: &Value) -> bool {
    kept["look"] != LOOK
        && ((key == "ui_dark" && v == true) || LOOK_1.iter().any(|(k, d)| *k == key && v == d))
}

/// A colour name from `allowed`, unless it is the default of the old look.
fn look_of(kept: &Value, key: &str, allowed: &[&'static str]) -> Option<&'static str> {
    let v = &kept[key];
    one_of(v, allowed).filter(|_| !old_look(kept, key, v))
}

fn mode_of(v: &Value) -> Option<(Mode, String)> {
    let n = |k: &str| v.get(k)?.as_u64().and_then(|n| u32::try_from(n).ok());
    let m = Mode {
        width: n("width")?,
        height: n("height")?,
        refresh_mhz: n("refresh_mhz")?,
    };
    let screen = v.get("screen")?.as_str()?;
    let hex = screen.len() == 64 && screen.bytes().all(|b| b.is_ascii_hexdigit());
    (m.sane() && hex).then(|| (m, screen.to_ascii_lowercase()))
}

impl Prefs {
    /// Read back from the file's text: each field is checked again, and a
    /// wrong or missing one takes its default.
    pub fn parse(text: &str) -> Self {
        let d = Self::default();
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            return d;
        };
        Self {
            natural_scrolling: v
                .get("natural_scrolling")
                .and_then(Value::as_bool)
                .unwrap_or(d.natural_scrolling),
            // The one scale for all screens of 0.3.6 and before is not taken
            // over: nobody knows for which screen it was.
            ui_scale: None,
            ui_scales: scales_of(&v["ui_scales"]),
            home_background: v
                .get("home_background")
                .and_then(background_of)
                .unwrap_or(d.home_background),
            idle_lock_seconds: v
                .get("idle_lock_seconds")
                .and_then(idle_lock_of)
                .unwrap_or(d.idle_lock_seconds),
            mode: v.get("mode").and_then(mode_of),
            time_zone: v
                .get("time_zone")
                .and_then(time_zone_of)
                .unwrap_or(d.time_zone),
            clock_local: v
                .get("clock_local")
                .and_then(Value::as_bool)
                .unwrap_or(d.clock_local),
            clock_hand: v.get("clock_hand").and_then(Value::as_i64),
            lock_hide: v
                .get("lock_hide")
                .and_then(lock_hide_of)
                .unwrap_or(d.lock_hide),
            remote_access: v
                .get("remote_access")
                .and_then(Value::as_bool)
                .unwrap_or(d.remote_access),
            remote_relay: v
                .get("remote_relay")
                .and_then(Value::as_str)
                .filter(|r| relay_ok(r))
                .map_or(d.remote_relay, str::to_string),
            home_hide: v
                .get("home_hide")
                .and_then(|h| names_of(h, &HOME_NOTES))
                .unwrap_or(d.home_hide),
            notes_cleared_at: v["notes_cleared_at"].as_u64(),
            reboot: v
                .get("reboot_schedule")
                .and_then(|r| crate::reboot_schedule::Schedule::from_json(r).ok())
                .unwrap_or(d.reboot),
            // Dark was the old default: nobody can be asked now whether it
            // was chosen, and the switch is on every page.
            ui_dark: v
                .get("ui_dark")
                .and_then(Value::as_bool)
                .filter(|on| !old_look(&v, "ui_dark", &Value::Bool(*on)))
                .unwrap_or(d.ui_dark),
            less_motion: v["less_motion"].as_bool().unwrap_or(d.less_motion),
            screen_off_seconds: v
                .get("screen_off_seconds")
                .and_then(screen_off_of)
                .unwrap_or(d.screen_off_seconds),
            brightness: v
                .get("brightness")
                .and_then(Value::as_u64)
                .and_then(crate::backlight::percent_ok),
            keyboard: v
                .get("keyboard")
                .and_then(|k| crate::keyboard::Settings::from_json(k).ok())
                .unwrap_or(d.keyboard),
            volume: v
                .get("volume")
                .and_then(Value::as_u64)
                .and_then(crate::sound::volume_ok)
                .unwrap_or(d.volume),
            sound_output: v
                .get("sound_output")
                .and_then(Value::as_str)
                .filter(|s| s.len() <= 500)
                .map(str::to_string),
            accent: look_of(&v, "accent", &ACCENTS).unwrap_or(d.accent),
            home_color: look_of(&v, "home_color", &PAPERS).unwrap_or(d.home_color),
            lock_color: look_of(&v, "lock_color", &PAPERS).unwrap_or(d.lock_color),
            work_panel: v.get("work_panel").and_then(Value::as_bool),
            status_window: v["status_window"].as_bool().unwrap_or(d.status_window),
            info_window: names_of(&v["info_window"], &INFO_ITEMS).unwrap_or(d.info_window),
        }
    }

    /// The screen in front is now `key`: its own scale counts.
    pub fn on_screen(&mut self, key: &str) {
        self.ui_scale = self
            .ui_scales
            .iter()
            .find_map(|(k, s)| (k == key).then_some(*s));
    }

    /// The scale that was just chosen is for the screen `key`.
    pub fn keep_scale(&mut self, key: &str) {
        self.ui_scales.retain(|(k, _)| k != key);
        if let Some(s) = self.ui_scale {
            self.ui_scales.push((key.to_string(), s));
        }
        let many = self.ui_scales.len().saturating_sub(SCREENS);
        self.ui_scales.drain(..many);
    }

    /// `state.prefs`.
    pub fn json(&self) -> Value {
        json!({
            "natural_scrolling": self.natural_scrolling,
            "ui_scale": self.ui_scale.map(|s| f64::from(s) / 100.0),
            "home_background": self.home_background,
            "idle_lock_seconds": self.idle_lock_seconds,
            "time_zone": self.time_zone,
            "clock_local": self.clock_local,
            "lock_hide": self.lock_hide,
            "home_hide": self.home_hide,
            "notes_cleared_at": self.notes_cleared_at,
            "reboot_schedule": crate::reboot_schedule::json_of(self.reboot.as_ref()),
            "ui_dark": self.ui_dark,
            "less_motion": self.less_motion,
            "screen_off_seconds": self.screen_off_seconds,
            "accent": self.accent,
            "home_color": self.home_color,
            "lock_color": self.lock_color,
            "work_panel": self.work_panel.unwrap_or(WORK_PANEL_DEFAULT),
            "status_window": self.status_window,
            "info_window": self.info_window,
        })
    }

    /// The file's content (adds the kept mode).
    fn file_json(&self) -> Value {
        let mut v = self.json();
        if let Some(m) = v.as_object_mut() {
            m.remove("ui_scale");
        }
        v["ui_scales"] = self
            .ui_scales
            .iter()
            .map(|(k, s)| json!({"screen": k, "scale": f64::from(*s) / 100.0}))
            .collect();
        v["look"] = LOOK.into();
        v["mode"] = match &self.mode {
            Some((m, screen)) => json!({"width": m.width, "height": m.height,
                "refresh_mhz": m.refresh_mhz, "screen": screen}),
            None => Value::Null,
        };
        // Only a real choice is kept.
        v["work_panel"] = self.work_panel.into();
        v["remote_access"] = self.remote_access.into();
        v["brightness"] = self.brightness.into();
        v["keyboard"] = self.keyboard.json();
        v["volume"] = self.volume.into();
        v["sound_output"] = self.sound_output.clone().into();
        v["remote_relay"] = self.remote_relay.clone().into();
        v["clock_hand"] = self.clock_hand.into();
        v
    }

    /// What the archive keeps of the settings (`sysbackup`): not what
    /// belongs to this computer's screen, clock or network.
    pub fn backup_json(&self) -> Value {
        let mut v = self.json();
        if let Some(m) = v.as_object_mut() {
            for k in ["ui_scale", "clock_local", "notes_cleared_at"] {
                m.remove(k);
            }
        }
        // Only a real choice is kept.
        v["work_panel"] = self.work_panel.into();
        v["look"] = LOOK.into();
        v
    }

    /// Settings kept on an archive come back: each one on its own, so one
    /// this version does not know changes nothing else. What was already
    /// chosen on this system stays.
    pub fn take_back(&mut self, kept: &Value) {
        let fresh = Self::default().backup_json();
        let now = self.backup_json();
        for (k, v) in kept.as_object().into_iter().flatten() {
            if old_look(kept, k, v) {
                continue;
            }
            if !v.is_null() && fresh.get(k).is_some() && now[k] == fresh[k] {
                let mut one = serde_json::Map::new();
                one.insert(k.clone(), v.clone());
                let _ = self.apply(&Value::Object(one));
            }
        }
    }

    /// `POST prefs`: any subset of the known keys. Everything is checked
    /// first; one wrong key or value changes nothing.
    pub fn apply(&mut self, body: &Value) -> Result<(), String> {
        let obj = body.as_object().ok_or("The request is not valid JSON.")?;
        let mut next = self.clone();
        for (k, v) in obj {
            match k.as_str() {
                "natural_scrolling" => {
                    next.natural_scrolling = v
                        .as_bool()
                        .ok_or("\"natural_scrolling\" must be true or false.")?;
                }
                "ui_scale" => {
                    next.ui_scale = scale_of(v)
                        .ok_or("\"ui_scale\" must be from 0.25 to 3 in steps of 0.01, or null.")?;
                }
                "home_background" => {
                    next.home_background = background_of(v)
                        .ok_or("\"home_background\" is not one of the backgrounds.")?;
                }
                "idle_lock_seconds" => {
                    next.idle_lock_seconds = idle_lock_of(v)
                        .ok_or("\"idle_lock_seconds\" must be 60, 300, 900 or 1800.")?;
                }
                "screen_off_seconds" => {
                    next.screen_off_seconds = screen_off_of(v)
                        .ok_or("\"screen_off_seconds\" must be 300, 600, 1800 or 0 (never).")?;
                }
                "time_zone" => {
                    next.time_zone =
                        time_zone_of(v).ok_or("\"time_zone\" must be a time zone name or null.")?;
                }
                "lock_hide" => {
                    next.lock_hide = lock_hide_of(v)
                        .ok_or("\"lock_hide\" must be a list of lock screen items.")?;
                }
                "ui_dark" => {
                    next.ui_dark = v.as_bool().ok_or("\"ui_dark\" must be true or false.")?;
                }
                "less_motion" => {
                    next.less_motion = v
                        .as_bool()
                        .ok_or("\"less_motion\" must be true or false.")?;
                }
                "accent" => {
                    next.accent =
                        one_of(v, &ACCENTS).ok_or("\"accent\" is not one of the colours.")?;
                }
                "home_color" => {
                    next.home_color =
                        one_of(v, &PAPERS).ok_or("\"home_color\" is not one of the colours.")?;
                }
                "lock_color" => {
                    next.lock_color =
                        one_of(v, &PAPERS).ok_or("\"lock_color\" is not one of the colours.")?;
                }
                "work_panel" => {
                    next.work_panel =
                        Some(v.as_bool().ok_or("\"work_panel\" must be true or false.")?);
                }
                "status_window" => {
                    next.status_window = v
                        .as_bool()
                        .ok_or("\"status_window\" must be true or false.")?;
                }
                "info_window" => {
                    next.info_window = names_of(v, &INFO_ITEMS)
                        .ok_or("\"info_window\" must be a list of information items.")?;
                }
                "home_hide" => {
                    next.home_hide = names_of(v, &HOME_NOTES)
                        .ok_or("\"home_hide\" must be a list of home notices that only inform.")?;
                }
                "notes_cleared_at" => {
                    next.notes_cleared_at =
                        Some(v.as_u64().ok_or("\"notes_cleared_at\" must be a time.")?);
                }
                "reboot_schedule" => {
                    next.reboot = crate::reboot_schedule::Schedule::from_json(v)?;
                }
                _ => return Err("The request has a setting that does not exist.".into()),
            }
        }
        *self = next;
        Ok(())
    }

    pub fn load_from(path: &Path) -> Self {
        match crate::read_small(path, 4096) {
            Ok(t) => Self::parse(&t),
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("alpd: the settings cannot be read, the usual ones count: {e}");
                }
                Self::default()
            }
        }
    }

    /// Write atomically: temporary file, fsync, rename, fsync the folder.
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let body = serde_json::to_string(&self.file_json()).map_err(|e| e.to_string())?;
        // One at a time: they share the name of the new file.
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let tmp = path.with_extension("json.tmp");
        let mut f = fs::File::create(&tmp).map_err(|e| e.to_string())?;
        f.write_all(body.as_bytes())
            .and_then(|()| f.sync_all())
            .map_err(|e| e.to_string())?;
        fs::rename(&tmp, path).map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            fs::File::open(dir)
                .and_then(|d| d.sync_all())
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

/// Start over: the preferences go too.
pub fn clear() {
    if let Err(e) = fs::remove_file(PATH)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!("alpd: the settings stay: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clear_time_survives_a_restart() {
        let mut p = Prefs::default();
        p.apply(&json!({"notes_cleared_at": 1_766_400_000u64}))
            .unwrap();
        let text = p.file_json().to_string();
        assert_eq!(Prefs::parse(&text).notes_cleared_at, Some(1_766_400_000));
        assert!(p.apply(&json!({"notes_cleared_at": "now"})).is_err());
    }

    #[test]
    fn the_switch_and_the_relay_survive_a_restart() {
        let f = std::env::temp_dir().join(format!("alp-prefs-remote-{}", std::process::id()));
        let p = Prefs {
            remote_access: true,
            remote_relay: "https://relay.example.org/".into(),
            ..Prefs::default()
        };
        p.save_to(&f).unwrap();
        let q = Prefs::load_from(&f);
        let _ = fs::remove_file(&f);
        assert!(q.remote_access);
        assert_eq!(q.remote_relay, "https://relay.example.org/");
        // Never shown through `POST prefs`, and a bad address is not kept.
        assert!(p.json().get("remote_relay").is_none());
        let bad = Prefs::parse(r#"{"remote_access": true, "remote_relay": "http://x.example/"}"#);
        assert!(bad.remote_access && bad.remote_relay.is_empty());
    }

    #[test]
    fn kept_settings_come_back_where_nothing_was_chosen() {
        let mut old = Prefs {
            ui_scale: Some(150),
            clock_local: true,
            remote_access: true,
            remote_relay: "https://relay.example.org/".into(),
            ..Prefs::default()
        };
        old.apply(
            &json!({"time_zone": "Etc/GMT-2", "ui_dark": false, "idle_lock_seconds": 900,
                "lock_hide": ["phones"], "work_panel": false}),
        )
        .unwrap();
        let mut kept = old.backup_json();
        for no in [
            "ui_scale",
            "clock_local",
            "mode",
            "remote_relay",
            "remote_access",
        ] {
            assert!(kept.get(no).is_none(), "{no}");
        }
        // One of a later version, and one that is no longer allowed.
        kept["later"] = json!({"a": 1});
        kept["home_background"] = json!("green");
        let mut new = Prefs::default();
        new.apply(&json!({"time_zone": "Etc/GMT-1"})).unwrap();
        new.take_back(&kept);
        assert_eq!(new.time_zone.as_deref(), Some("Etc/GMT-1"), "just chosen");
        assert_eq!((new.ui_dark, new.idle_lock_seconds), (false, 900));
        assert_eq!(
            (new.lock_hide.clone(), new.work_panel),
            (vec!["phones"], Some(false))
        );
        assert_eq!(
            (new.ui_scale, new.clock_local, new.remote_access),
            (None, false, false)
        );
        assert_eq!(new.home_background, "blue");
        let same = new.clone();
        for odd in [json!(null), json!([1]), json!("x")] {
            new.take_back(&odd);
        }
        assert_eq!(new, same);
    }

    #[test]
    fn colours_are_names_from_the_list_and_kept() {
        let mut p = Prefs::default();
        assert_eq!(
            (p.accent, p.home_color, p.lock_color),
            ("pine", "landscape", "landscape")
        );
        p.apply(&json!({"accent": "teal", "home_color": "mint", "lock_color": "slate"}))
            .unwrap();
        let q = Prefs::parse(&p.file_json().to_string());
        assert_eq!(
            (q.accent, q.home_color, q.lock_color),
            ("teal", "mint", "slate")
        );
        for bad in [
            json!({"accent": "#ff0000"}),
            json!({"accent": "blue; }"}),
            json!({"home_color": "blue"}),
            json!({"lock_color": 1}),
        ] {
            assert!(p.apply(&bad).is_err(), "{bad}");
        }
        assert_eq!(
            Prefs::parse(r#"{"accent": "url(x)"}"#).accent,
            Prefs::default().accent
        );
    }

    #[test]
    fn the_status_window_and_its_information_items_are_kept() {
        let mut p = Prefs::default();
        assert!(p.status_window && p.info_window.is_empty());
        p.apply(&json!({"status_window": false, "info_window": ["disks", "system", "disks"]}))
            .unwrap();
        assert_eq!(p.json()["info_window"], json!(["system", "disks"]));
        let q = Prefs::parse(&p.file_json().to_string());
        assert_eq!(
            (q.status_window, q.info_window),
            (false, vec!["system", "disks"])
        );
        for bad in [
            json!({"status_window": "no"}),
            json!({"info_window": ["cpu"]}),
            json!({"info_window": "system"}),
        ] {
            assert!(p.apply(&bad).is_err(), "{bad}");
        }
        let odd = Prefs::parse(r#"{"status_window": 1, "info_window": ["phones"]}"#);
        assert!(odd.status_window && odd.info_window.is_empty());
    }

    #[test]
    fn only_a_choice_about_the_work_panel_is_kept() {
        let mut p = Prefs::default();
        assert_eq!(p.json()["work_panel"], json!(WORK_PANEL_DEFAULT));
        assert_eq!(p.file_json()["work_panel"], Value::Null);
        assert!(p.apply(&json!({"work_panel": "no"})).is_err());
        p.apply(&json!({"work_panel": false})).unwrap();
        assert_eq!(p.json()["work_panel"], json!(false));
        let q = Prefs::parse(&p.file_json().to_string());
        assert_eq!(q.work_panel, Some(false));
        // Another setting saved meanwhile does not make a choice.
        let q = Prefs::parse(&Prefs::default().file_json().to_string());
        assert_eq!(q.work_panel, None);
    }

    #[test]
    fn the_restart_schedule_is_off_by_default_kept_and_checked() {
        let mut p = Prefs::default();
        assert_eq!(p.json()["reboot_schedule"], json!({"every": "off"}));
        let week = json!({"every": "week", "time": "03:30", "weekday": "sun"});
        p.apply(&json!({ "reboot_schedule": week })).unwrap();
        assert_eq!(p.json()["reboot_schedule"], week);
        let f = std::env::temp_dir().join(format!("alp-prefs-reboot-{}", std::process::id()));
        p.save_to(&f).unwrap();
        let q = Prefs::load_from(&f);
        let _ = fs::remove_file(&f);
        assert_eq!(q.reboot, p.reboot, "kept across a restart");
        // A wrong one changes nothing, and says why.
        let e = p
            .apply(&json!({"reboot_schedule": {"every": "month", "time": "03:00", "day": 31}}))
            .unwrap_err();
        assert!(e.contains("1 to 28"), "{e}");
        assert_eq!(p.json()["reboot_schedule"], week);
        // A hand-edited file with a wrong one reads as off.
        assert_eq!(
            Prefs::parse(r#"{"reboot_schedule": {"every": "day", "time": "25:00"}}"#).reboot,
            None
        );
        p.apply(&json!({"reboot_schedule": {"every": "off"}}))
            .unwrap();
        assert_eq!(p.reboot, None);
    }

    #[test]
    fn the_dark_look_is_off_by_default_kept_and_checked() {
        let mut p = Prefs::default();
        assert_eq!(p.json()["ui_dark"], false);
        p.apply(&json!({"ui_dark": true})).unwrap();
        assert!(Prefs::parse(&p.file_json().to_string()).ui_dark, "kept");
        assert!(p.apply(&json!({"ui_dark": "yes"})).is_err());
        assert!(p.ui_dark, "a wrong value changes nothing");
    }

    #[test]
    fn the_old_look_becomes_the_new_one_and_a_choice_stays() {
        let old = Prefs::parse(
            r#"{"ui_dark": true, "accent": "blue", "home_color": "mint", "lock_color": "lavender"}"#,
        );
        assert_eq!(
            (old.ui_dark, old.accent, old.home_color, old.lock_color),
            (false, "pine", "mint", "landscape")
        );
        // So do those that an archive of an earlier version kept.
        let mut back = Prefs::default();
        back.take_back(&json!({"ui_dark": true, "accent": "blue", "home_color": "rose"}));
        assert_eq!(
            (back.ui_dark, back.accent, back.home_color),
            (false, "pine", "rose")
        );
        // Chosen now, the same colours stay.
        let mut p = Prefs::default();
        p.apply(&json!({"accent": "blue", "home_color": "sky", "lock_color": "lavender"}))
            .unwrap();
        assert_eq!(Prefs::parse(&p.file_json().to_string()), p);
    }

    #[test]
    fn less_motion_is_off_by_default_kept_and_checked() {
        let mut p = Prefs::default();
        assert_eq!(p.json()["less_motion"], false);
        p.apply(&json!({"less_motion": true})).unwrap();
        assert!(Prefs::parse(&p.file_json().to_string()).less_motion, "kept");
        assert!(p.apply(&json!({"less_motion": 1})).is_err());
    }

    #[test]
    fn the_screen_off_time_and_brightness_are_kept_and_checked() {
        let mut p = Prefs::default();
        assert_eq!(p.json()["screen_off_seconds"], 300);
        for good in SCREEN_OFFS {
            p.apply(&json!({ "screen_off_seconds": good })).unwrap();
            assert_eq!(
                Prefs::parse(&p.file_json().to_string()).screen_off_seconds,
                good
            );
        }
        for bad in [json!(1), json!(-5), json!("never"), json!(null)] {
            assert!(p.apply(&json!({ "screen_off_seconds": bad })).is_err());
        }
        assert_eq!(p.screen_off_seconds, 0, "a wrong value changes nothing");
        // The brightness has its own route: it moves the screen.
        assert!(p.apply(&json!({"brightness": 50})).is_err());
        p.brightness = Some(40);
        assert_eq!(
            Prefs::parse(&p.file_json().to_string()).brightness,
            Some(40)
        );
        // A hand-edited file cannot make the screen black.
        for bad in ["0", "3", "101", "\"x\"", "null"] {
            let q = Prefs::parse(&format!(r#"{{"brightness": {bad}}}"#));
            assert_eq!(q.brightness, None, "{bad}");
        }
    }

    #[test]
    fn the_sound_is_kept_and_a_damaged_one_is_the_first_setting() {
        let mut p = Prefs::default();
        assert_eq!((p.volume, &p.sound_output), (60, &None));
        p.volume = 0;
        p.sound_output = Some("card|speaker".into());
        let q = Prefs::parse(&p.file_json().to_string());
        assert_eq!((q.volume, q.sound_output), (0, p.sound_output.clone()));
        // The sound has its own route: it moves the speakers.
        assert!(p.apply(&json!({"volume": 50})).is_err());
        let q = Prefs::parse(r#"{"volume": 300, "sound_output": 7}"#);
        assert_eq!((q.volume, q.sound_output), (60, None));
    }

    #[test]
    fn the_keyboard_is_kept_and_a_damaged_one_is_english() {
        let mut p = Prefs::default();
        assert_eq!(p.keyboard.layouts, ["us"]);
        p.keyboard.layouts = vec!["us", "il"];
        assert_eq!(
            Prefs::parse(&p.file_json().to_string()).keyboard,
            p.keyboard
        );
        assert!(p.apply(&json!({"keyboard": {"layouts": ["de"]}})).is_err());
        // A file that would leave no letters a to z.
        let q = Prefs::parse(r#"{"keyboard": {"layouts": ["il"], "switch": "alt_shift"}}"#);
        assert_eq!(q.keyboard.layouts, ["us"]);
    }

    #[test]
    fn only_https_relays_with_plain_characters() {
        assert!(relay_ok("https://relay.example.org:8443"));
        assert!(!relay_ok("https://"));
        assert!(!relay_ok("relay.example.org"));
        assert!(!relay_ok("https://a b"));
    }

    #[test]
    fn only_information_notices_can_be_hidden() {
        let mut p = Prefs::default();
        p.apply(&json!({"home_hide": ["phone"]})).unwrap();
        assert_eq!(p.home_hide, ["phone"]);
        assert_eq!(p.json()["home_hide"], json!(["phone"]));
        assert_eq!(
            Prefs::parse(&p.file_json().to_string()).home_hide,
            ["phone"]
        );
        // A problem (no network, no backup disk, no recovery code) never.
        for bad in ["network", "where", "recovery", "password", "pwreopen"] {
            assert!(p.apply(&json!({"home_hide": [bad]})).is_err(), "{bad}");
        }
        assert!(p.apply(&json!({"home_hide": "phone"})).is_err());
        assert_eq!(
            Prefs::parse(r#"{"home_hide": ["where"]}"#).home_hide,
            Vec::<&str>::new()
        );
        p.apply(&json!({"home_hide": []})).unwrap();
        assert!(p.home_hide.is_empty());
    }

    #[test]
    fn only_listed_values_are_taken() {
        let mut p = Prefs::default();
        assert_eq!(
            p.json(),
            json!({"natural_scrolling": true, "ui_scale": null, "home_background": "blue",
                   "idle_lock_seconds": 300, "time_zone": null, "clock_local": false,
                   "lock_hide": [], "home_hide": [], "reboot_schedule": {"every": "off"},
                   "ui_dark": false, "less_motion": false, "screen_off_seconds": 300, "accent": "pine", "home_color": "landscape", "lock_color": "landscape",
                   "work_panel": true, "status_window": true, "info_window": [], "notes_cleared_at": null})
        );
        // The lock screen's hidden items: only listed names, in one order.
        p.apply(&json!({"lock_hide": ["space", "phones", "space"]}))
            .unwrap();
        assert_eq!(p.json()["lock_hide"], json!(["phones", "space"]));
        for bad in [json!(["health"]), json!("phones"), json!([1])] {
            assert!(p.apply(&json!({"lock_hide": bad})).is_err());
        }
        assert_eq!(
            Prefs::parse(&p.file_json().to_string()).lock_hide,
            ["phones", "space"]
        );
        p.apply(&json!({"lock_hide": []})).unwrap();
        // "clock_local" is set only through clock/base, never through prefs.
        assert!(p.apply(&json!({"clock_local": true})).is_err());
        // A time zone is taken by its shape only; null goes back to UTC.
        p.apply(&json!({"time_zone": "Etc/GMT-2"})).unwrap();
        assert_eq!(p.json()["time_zone"], "Etc/GMT-2");
        for bad in ["", "/etc/passwd", "a/../b", "a b", "a/b/c/d", "x;y"] {
            assert!(p.apply(&json!({"time_zone": bad})).is_err(), "{bad}");
        }
        assert!(p.apply(&json!({"time_zone": "z".repeat(65)})).is_err());
        assert!(p.apply(&json!({"time_zone": 2})).is_err());
        assert_eq!(p.time_zone.as_deref(), Some("Etc/GMT-2"));
        assert_eq!(Prefs::parse(r#"{"time_zone": "../x"}"#).time_zone, None);
        p.apply(&json!({"time_zone": null})).unwrap();
        assert_eq!(p.time_zone, None);
        p.apply(&json!({"ui_scale": 1.5})).unwrap();
        assert_eq!(p.ui_scale, Some(150));
        assert_eq!(p.json()["ui_scale"], 1.5);
        // Smaller than 100% too (owner, Phase 3 of setup v3).
        p.apply(&json!({"ui_scale": 0.5})).unwrap();
        assert_eq!(p.ui_scale, Some(50));
        p.apply(&json!({"ui_scale": 0.75})).unwrap();
        assert_eq!(
            (p.ui_scale, p.json()["ui_scale"].clone()),
            (Some(75), json!(0.75))
        );
        for ok in [0.25, 1.1, 3.0] {
            p.apply(&json!({ "ui_scale": ok })).unwrap();
            assert_eq!(p.json()["ui_scale"], ok);
        }
        for bad in [0.24, 3.01, 1.255, 0.0, -1.0] {
            assert!(p.apply(&json!({ "ui_scale": bad })).is_err(), "{bad}");
        }
        p.apply(&json!({"ui_scale": 1.5})).unwrap();
        // One wrong value changes nothing.
        assert!(
            p.apply(&json!({"natural_scrolling": false, "ui_scale": 4}))
                .is_err()
        );
        assert!(p.natural_scrolling);
        assert!(
            p.apply(&json!({"home_background": "https://x/y.jpg"}))
                .is_err()
        );
        assert!(p.apply(&json!({"mode": {}})).is_err());
        // No "never" (0) and no other numbers.
        assert!(p.apply(&json!({"idle_lock_seconds": 0})).is_err());
        assert!(p.apply(&json!({"idle_lock_seconds": 301})).is_err());
        p.apply(&json!({"idle_lock_seconds": 900})).unwrap();
        assert_eq!(p.idle_lock_seconds, 900);
        assert!(p.apply(&json!([1])).is_err());
        p.apply(&json!({"ui_scale": null, "natural_scrolling": false}))
            .unwrap();
        assert_eq!((p.ui_scale, p.natural_scrolling), (None, false));
    }

    #[test]
    fn every_screen_keeps_its_own_scale() {
        let mut p = Prefs::default();
        // The field report: 200% on a 4K screen, then a small one.
        p.apply(&json!({"ui_scale": 2})).unwrap();
        p.keep_scale("big@3840");
        p.on_screen("small@1280");
        assert_eq!(p.ui_scale, None, "a new screen starts automatic");
        p.apply(&json!({"ui_scale": 0.75})).unwrap();
        p.keep_scale("small@1280");
        let mut p = Prefs::parse(&p.file_json().to_string());
        assert_eq!(p.ui_scale, None);
        p.on_screen("big@3840");
        assert_eq!(p.ui_scale, Some(200));
        p.on_screen("small@1280");
        assert_eq!(p.ui_scale, Some(75));
        // Automatic again.
        p.apply(&json!({"ui_scale": null})).unwrap();
        p.keep_scale("small@1280");
        assert_eq!(p.ui_scales.len(), 1);
        for n in 0..40 {
            p.apply(&json!({"ui_scale": 1.5})).unwrap();
            p.keep_scale(&format!("{:016x}@16384", n));
        }
        assert_eq!(p.ui_scales.len(), SCREENS);
        assert!(p.file_json().to_string().len() < 3000);
    }

    #[test]
    fn the_file_is_checked_again_when_read() {
        let p = Prefs::parse(
            r#"{"natural_scrolling": "yes", "ui_scale": 1.75,
                "ui_scales": [{"screen": "a@1", "scale": 1.75}, {"screen": "b", "scale": 9}, 3], "home_background": "../x",
                "mode": {"width": 1920, "height": 1080, "refresh_mhz": 60000, "screen": "zz"}}"#,
        );
        assert!(p.natural_scrolling);
        assert_eq!((p.ui_scale, p.ui_scales), (None, vec![("a@1".into(), 175)]));
        assert_eq!(p.home_background, "blue");
        assert_eq!(p.mode, None);
        assert_eq!(
            Prefs::parse(r#"{"idle_lock_seconds": 0}"#).idle_lock_seconds,
            300
        );
        assert_eq!(Prefs::parse("not json"), Prefs::default());

        let dir = std::env::temp_dir().join(format!("alp-prefs-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let f = dir.join("prefs.json");
        let mut p = Prefs {
            ui_scales: vec![("a@1920".into(), 125)],
            ..Prefs::default()
        };
        let m = Mode {
            width: 1920,
            height: 1080,
            refresh_mhz: 60000,
        };
        p.mode = Some((m, "a".repeat(64)));
        p.save_to(&f).unwrap();
        assert_eq!(Prefs::load_from(&f), p);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prefs_parse_apply_round_trip() {
        // ---------- helpers ----------
        let parse = |s: &str| Prefs::parse(s);
        let apply = |prefs: &mut Prefs, body: &Value| prefs.apply(body);

        // ---------- parsing tests ----------
        // unknown keys are ignored
        let prefs = parse(r#"{"natural_scrolling": false, "x": 1}"#);
        assert!(
            !prefs.natural_scrolling,
            "parse unknown key ignored: natural_scrolling false"
        );
        assert_eq!(
            prefs.ui_scale, None,
            "parse unknown key ignored: ui_scale default"
        );
        assert_eq!(
            prefs.home_background, BACKGROUNDS[0],
            "parse unknown key ignored: home_background default"
        );
        assert_eq!(
            prefs.idle_lock_seconds, IDLE_LOCK_DEFAULT,
            "parse unknown key ignored: idle_lock_seconds default"
        );
        assert_eq!(
            prefs.time_zone, None,
            "parse unknown key ignored: time_zone default"
        );
        assert!(
            !prefs.clock_local,
            "parse unknown key ignored: clock_local default"
        );
        assert_eq!(
            prefs.lock_hide,
            Vec::<&str>::new(),
            "parse unknown key ignored: lock_hide default"
        );

        // duplicate keys – last value wins
        let prefs = parse(r#"{"clock_local": false, "clock_local": true}"#);
        assert!(prefs.clock_local, "parse duplicate keys: clock_local true");

        // CRLF whitespace is fine
        let prefs = parse("{\r\n\"clock_local\": true\r\n}");
        assert!(prefs.clock_local, "parse CRLF: clock_local true");

        // empty text -> default
        assert_eq!(parse(""), Prefs::default(), "parse empty string -> default");

        // array -> default
        assert_eq!(parse("[]"), Prefs::default(), "parse array -> default");

        // time_zone "../etc" is dropped
        let prefs = parse(r#"{"time_zone": "../etc"}"#);
        assert_eq!(prefs.time_zone, None, "parse invalid time_zone -> None");

        // time_zone "Etc/GMT-1" kept
        let prefs = parse(r#"{"time_zone": "Etc/GMT-1"}"#);
        assert_eq!(
            prefs.time_zone,
            Some("Etc/GMT-1".to_string()),
            "parse valid time_zone"
        );

        // lock_hide ["backup","phones"] reordered
        let prefs = parse(r#"{"lock_hide": ["backup", "phones"]}"#);
        assert_eq!(
            prefs.lock_hide,
            vec!["phones", "backup"],
            "parse lock_hide reordered"
        );

        // lock_hide with unknown name -> empty
        let prefs = parse(r#"{"lock_hide": ["backup", "unknown"]}"#);
        assert_eq!(
            prefs.lock_hide,
            Vec::<&str>::new(),
            "parse lock_hide unknown -> empty"
        );

        // ---------- round‑trip tests ----------
        // create a temporary directory
        let dir = std::env::temp_dir().join(format!("alp-prefs-rt-{}", std::process::id()));
        let path = dir.join("prefs.json");
        std::fs::create_dir_all(&dir).expect("create temp dir");

        // prefs to round‑trip
        let round_prefs = Prefs {
            natural_scrolling: false,
            ui_scales: vec![("a@1920".into(), 150)],
            idle_lock_seconds: 900,
            time_zone: Some("Etc/GMT-1".to_string()),
            clock_local: true,
            clock_hand: Some(-7200),
            lock_hide: vec!["network"],
            ..Prefs::default()
        };

        // save and load
        round_prefs.save_to(&path).expect("save prefs");
        let loaded = Prefs::load_from(&path);
        assert_eq!(round_prefs, loaded, "round‑trip: loaded prefs match");

        // file > 4096 bytes -> default
        let big_path = dir.join("big.json");
        let mut f = std::fs::File::create(&big_path).expect("create big file");
        f.write_all(&[b'a'; 4097]).expect("write big file");
        let big_prefs = Prefs::load_from(&big_path);
        assert_eq!(big_prefs, Prefs::default(), "load_from > 4096 -> default");

        // clean up
        std::fs::remove_dir_all(&dir).expect("remove temp dir");

        // ---------- apply tests ----------
        // helper to compare unchanged prefs
        let unchanged = |prefs: &Prefs, orig: &Prefs| {
            assert_eq!(prefs, orig, "prefs unchanged after bad apply")
        };

        // wrong type for natural_scrolling
        let mut prefs = Prefs::default();
        let body = json!({"natural_scrolling": "yes"});
        let err = apply(&mut prefs, &body).is_err();
        assert!(err, "apply: natural_scrolling wrong type");
        unchanged(&prefs, &Prefs::default());

        // wrong type for ui_scale
        let mut prefs = Prefs::default();
        let body = json!({"ui_scale": "big"});
        assert!(
            apply(&mut prefs, &body).is_err(),
            "apply: ui_scale wrong type (string)"
        );
        unchanged(&prefs, &Prefs::default());

        let mut prefs = Prefs::default();
        let body = json!({"ui_scale": 4});
        assert!(
            apply(&mut prefs, &body).is_err(),
            "apply: ui_scale wrong type (int)"
        );
        unchanged(&prefs, &Prefs::default());

        // wrong idle_lock_seconds
        let mut prefs = Prefs::default();
        let body = json!({"idle_lock_seconds": -1});
        assert!(
            apply(&mut prefs, &body).is_err(),
            "apply: idle_lock_seconds negative"
        );
        unchanged(&prefs, &Prefs::default());

        let mut prefs = Prefs::default();
        let body = json!({"idle_lock_seconds": 61});
        assert!(
            apply(&mut prefs, &body).is_err(),
            "apply: idle_lock_seconds invalid"
        );
        unchanged(&prefs, &Prefs::default());

        // wrong time_zone
        let mut prefs = Prefs::default();
        let body = json!({"time_zone": 5});
        assert!(
            apply(&mut prefs, &body).is_err(),
            "apply: time_zone wrong type"
        );
        unchanged(&prefs, &Prefs::default());

        // wrong lock_hide
        let mut prefs = Prefs::default();
        let body = json!({"lock_hide": "phones"});
        assert!(
            apply(&mut prefs, &body).is_err(),
            "apply: lock_hide wrong type"
        );
        unchanged(&prefs, &Prefs::default());

        // wrong home_background
        let mut prefs = Prefs::default();
        let body = json!({"home_background": 1});
        assert!(
            apply(&mut prefs, &body).is_err(),
            "apply: home_background wrong type"
        );
        unchanged(&prefs, &Prefs::default());

        // unknown key
        let mut prefs = Prefs::default();
        let body = json!({"nope": true});
        assert!(apply(&mut prefs, &body).is_err(), "apply: unknown key");
        unchanged(&prefs, &Prefs::default());

        // non‑object body
        let mut prefs = Prefs::default();
        let body = json!([1]);
        assert!(apply(&mut prefs, &body).is_err(), "apply: non‑object body");
        unchanged(&prefs, &Prefs::default());

        // one key wrong among many
        let mut prefs = Prefs::default();
        let body = json!({"natural_scrolling": false, "ui_scale": "big"});
        assert!(
            apply(&mut prefs, &body).is_err(),
            "apply: mixed good & bad keys"
        );
        unchanged(&prefs, &Prefs::default());

        // ok case
        let mut prefs = Prefs::default();
        let body = json!({"idle_lock_seconds": 60, "ui_scale": null});
        assert!(
            apply(&mut prefs, &body).is_ok(),
            "apply: ok with idle_lock_seconds & null ui_scale"
        );
        assert_eq!(prefs.idle_lock_seconds, 60, "apply: idle_lock_seconds set");
        assert_eq!(prefs.ui_scale, None, "apply: ui_scale set to None");
        assert!(!prefs.clock_local, "apply: other fields unchanged");
    }
}
