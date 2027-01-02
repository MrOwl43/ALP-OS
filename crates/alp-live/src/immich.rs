// SPDX-License-Identifier: AGPL-3.0-or-later
//! Immich on ALP-OS Live (ADR 0015, docs/plans/live-immich.md, ADR 0011,
//! ADR 0014): preparing its folders, its state, the admin account (API key
//! only), the family account for phones, the device certificate.
//!
//! Immich runs rootless under the `immich` user (uid 50000, Quadlet pod in
//! the image) and only while the index and the archive are open: database
//! and thumbnails in the index on the stick, originals on the archive.
//! `alp-immich.service` runs `alpctl live immich prepare` and then starts
//! `user@50000.service`. alpd talks to Immich on 127.0.0.1:2283.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::fail::Fail;
use crate::http;

pub const API: &str = "127.0.0.1:2283";
/// The `immich` user (image/extra/usr/lib/sysusers.d/alp-immich.conf); the
/// archive's exFAT/NTFS disk is mounted with this uid (ADR 0014).
pub const UID: u32 = 50000;
/// Immich's index data (database, thumbnails, videos, the user's podman
/// store) in the encrypted index on the stick (ADR 0011), owned by `UID`.
pub const DATA: &str = "/var/lib/alp-index/immich";
/// The `immich` user's home: `DATA` bind-mounted while Immich runs (the
/// Quadlet units use this path; `/var` itself is RAM on Live).
pub const HOME: &str = "/var/lib/immich";
/// Podman's image store for the immich user (`rootless_storage_path` in
/// /etc/containers/storage.conf): a mount point `prepare_store` binds from
/// [`store_source`]. Kept apart from [`DATA`]: on Live a pool's `@immich` is
/// bound over `DATA` when the archive opens, and an unpack made before that
/// (it starts when the index opens) must stay valid (owner's 0.2.92 test).
pub const STORE: &str = "/var/lib/alp-store";
/// Live: the store's folder in the index, a sibling of [`DATA`].
pub const LIVE_STORE: &str = "/var/lib/alp-index/immich-store";
/// The decrypted archive folder (gocryptfs, ADR 0014).
pub const ARCHIVE_FILES: &str = "/var/lib/alp-pool/files";
/// Immich's originals (upload, library, database dumps) on the archive
/// (`archive::immich_originals_dir()` in ADR 0014).
pub const ORIGINALS: &str = "/var/lib/alp-pool/files/immich";
/// The small pictures and lighter videos it makes (`/data` in its
/// container), on the system disk.
pub const PICTURES: &str = "/var/lib/immich/data";
/// Runtime folder: the database password file and the originals bind.
pub const RUN: &str = "/run/alp/immich";
/// `ORIGINALS` bind-mounted here (`/var/lib/alp-pool` is root-only).
pub const ORIGINALS_BIND: &str = "/run/alp/immich/originals";
/// The folders on the archive the server sees under `/data`.
pub const ORIGINAL_DIRS: [&str; 3] = ["upload", "library", "backups"];
/// The archive's imported photos (ADR 0051), bound here; the server sees
/// them read-only at [`IMPORTS_SEEN`], as an external library.
pub const IMPORTS_BIND: &str = "/run/alp/immich/cameras";
const IMPORTS_SEEN: &str = "/archive/Cameras";
const IMPORTS_NAME: &str = "ALPArchive imports";
/// alpd's own Immich secrets in the index (root, 0700).
pub const SECRETS: &str = "/var/lib/alp-index/alp/immich";
pub const ADMIN_EMAIL: &str = "admin@alparchive.local";
pub const FAMILY_EMAIL: &str = "family@alparchive.local";
/// System unit that starts Immich's user services (image/units).
pub const UNIT: &str = "alp-immich.service";
/// System unit that unpacks Immich's images as soon as the index is open,
/// before the archive exists (ADR 0015 addendum 2026-12-14).
pub const IMAGES_UNIT: &str = "alp-immich-images.service";
/// Progress of `alp-immich-load` (image/extra/usr/lib/alp), written by
/// the immich user into a file `prepare_store` makes for it (T21).
pub const LOAD_STATUS: &str = "/run/alp/immich/load-status";
/// The Immich web gallery for the kiosk only (loopback; T16).
pub const CONSOLE_URL: &str = "http://127.0.0.1:2283/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Off,
    Starting,
    Ready,
    Failed(String),
}

/// Does the photo service answer? At most [`PING_SECS`]: this runs inside
/// the console's state answer, and a busy service must not hold that up.
pub fn ping() -> bool {
    http::request_within(PING_SECS, API, "GET", "/api/server/ping", &[], None)
        .ok()
        .and_then(|r| r.json())
        .is_some_and(|v| v["res"] == "pong")
}

/// How long a photo service that answered before may stay silent and
/// still count as ready. While it takes in videos from a phone on a slow
/// disk it can miss a ping for minutes (alpha 0.2.6 field report: the
/// gallery left the computer's screen with "still starting" during a video
/// backup). A service that really stopped shows as failed below, at once.
const PING_SECS: u64 = 5;
const BUSY_GRACE: Duration = Duration::from_secs(600);

/// When the photo service last answered a ping.
static LAST_PONG: Mutex<Option<Instant>> = Mutex::new(None);

/// Ready when it answers now, or answered within `grace` and is only busy.
fn ready_now(pong: bool, last: &mut Option<Instant>, now: Instant, grace: Duration) -> bool {
    if pong {
        *last = Some(now);
        return true;
    }
    last.is_some_and(|t| now.duration_since(t) < grace)
}

/// Why the photo service stays off while a disk of the archive is missing.
const READ_ONLY: &str =
    "The gallery needs every disk of your archive, and one is missing. Your photos are in Files.";

/// The last answer of [`state`], and that one thread asks now.
static LAST_STATE: Mutex<Option<(Instant, State)>> = Mutex::new(None);
static ASKING: Mutex<()> = Mutex::new(());
/// So old may an answer be for who comes while another one asks.
const SHARED: Duration = Duration::from_secs(20);

/// How the photo service is. A slow one is asked once at a time: who comes
/// meanwhile gets the last answer, if it is not old.
pub fn state() -> State {
    let last = || {
        LAST_STATE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    // Known without asking, and at once.
    if !crate::index::is_open() || !crate::archive::is_open() || crate::pool::is_degraded() {
        *last() = None;
        return look();
    }
    let _one = match ASKING.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            if let Some((_, s)) = last().clone().filter(|(t, _)| t.elapsed() < SHARED) {
                return s;
            }
            ASKING
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        }
    };
    let s = look();
    *last() = Some((Instant::now(), s.clone()));
    s
}

fn look() -> State {
    // Never held across the ping or a command: the console's state answer
    // comes through here from several threads.
    let last = || {
        LAST_PONG
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    if !crate::index::is_open() || !crate::archive::is_open() {
        *last() = None;
        return State::Off;
    }
    // Its database is on the archive, which nothing is written to now.
    if crate::pool::is_degraded() {
        *last() = None;
        return State::Failed(READ_ONLY.into());
    }
    // The gallery is being brought back from the archive's own backup:
    // nothing may use the photo service until that ended.
    let restoring = crate::immich_restore::pending();
    if ping() {
        ready_now(true, &mut last(), Instant::now(), BUSY_GRACE);
        return if restoring {
            State::Starting
        } else {
            State::Ready
        };
    }
    let is_failed = |args: &[&str]| {
        Command::new("timeout")
            .args(["3", "systemctl"])
            .args(args)
            .status()
            .is_ok_and(|s| s.success())
    };
    // The system unit, or one of the pod's units in the immich user's
    // manager after its restarts ran out (a failed image load leaves the
    // pod's units only inactive: look at the loader itself too).
    let failed = is_failed(&["is-failed", "--quiet", UNIT])
        || user_units_failed(&[
            "immich-images.service",
            "immich-server.service",
            "immich-postgres.service",
            "immich-valkey.service",
        ]);
    if failed {
        *last() = None;
        return State::Failed(
            "The photo service did not start. Restart the computer; if this stays, save a diagnosis for help."
                .into(),
        );
    }
    // A skipped start (its folders were not mounted) never fails: it
    // would look like "starting" for ever (T14).
    // Not once the archive is mounted now: then the unit was started a moment
    // too early (owner's 0.2.92 test: the archive opened later in the same
    // boot and nothing started the photo service) and alpd starts it again.
    if !is_mount_point(ARCHIVE_FILES) && unit_show().is_some_and(|o| condition_failed(&o)) {
        return State::Failed(
            "The photo service could not start because the archive was not ready. Restart the computer."
                .into(),
        );
    }
    // Only busy, not stopped: a unit that is not running gets started
    // again by alpd, which needs to see "starting".
    if !restoring && !unit_inactive() && ready_now(false, &mut last(), Instant::now(), BUSY_GRACE) {
        return State::Ready;
    }
    State::Starting
}

/// Is one of `units` failed in the immich user's own manager? Asked as that
/// user (`setpriv`, no PAM; a timeout counts as not failed): `systemctl --machine=immich@` opens a PAM
/// "login" session, which the console's pam_access refuses, so the check
/// never worked and filled the journal (owner's laptop boot log, 0.2.2).
fn user_units_failed(units: &[&str]) -> bool {
    let uid = UID.to_string();
    // At most 3 s: this runs inside the console's state answer, and the
    // user manager can be slow to answer while it starts the pod (CI run
    // 40853549298: the state did not answer in 10 s).
    Command::new("timeout")
        .args([
            "3",
            "setpriv",
            "--reuid",
            &uid,
            "--regid",
            &uid,
            "--clear-groups",
            "--",
        ])
        .args(["env", &format!("XDG_RUNTIME_DIR=/run/user/{uid}")])
        .args(["systemctl", "--user", "is-failed", "--quiet"])
        .args(units)
        .status()
        .is_ok_and(|s| s.success())
}

fn unit_show() -> Option<String> {
    let o = Command::new("timeout")
        .args([
            "5",
            "systemctl",
            "show",
            "-p",
            "ActiveState",
            "-p",
            "ConditionResult",
            "-p",
            "ConditionTimestampMonotonic",
            UNIT,
        ])
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&o.stdout).into_owned())
}

fn show_value<'a>(show: &'a str, key: &str) -> Option<&'a str> {
    show.lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
}

/// `systemctl show` output: the unit was started, but a condition skipped it.
pub fn condition_failed(show: &str) -> bool {
    show_value(show, "ActiveState") == Some("inactive")
        && show_value(show, "ConditionResult") == Some("no")
        && show_value(show, "ConditionTimestampMonotonic")
            .is_some_and(|t| t != "0" && !t.is_empty())
}

/// `alp-immich.service` is not running and not starting (nobody started
/// it, e.g. alpd restarted, or it was stopped while the disk was full).
/// A start that a condition skipped counts too once the archive is open
/// ([`start_needed`]).
pub fn unit_inactive() -> bool {
    let archive = is_mount_point(ARCHIVE_FILES);
    unit_show().is_some_and(|o| start_needed(&o, archive))
}

/// The unit runs or is starting: there is something to stop.
pub fn unit_running() -> bool {
    unit_show().is_some_and(|o| {
        matches!(
            show_value(&o, "ActiveState"),
            Some("active" | "activating" | "reloading")
        )
    })
}

/// `systemctl show` output of the unit: is it down and due a start? Not
/// when a skipped start still has its reason (the archive is not mounted).
pub fn start_needed(show: &str, archive_mounted: bool) -> bool {
    show_value(show, "ActiveState") == Some("inactive")
        && (archive_mounted || !condition_failed(show))
}

/// What `alp-immich-load` reports (see `LOAD_STATUS`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Load {
    pub state: String,
    pub part: u64,
    pub parts: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

/// `key=value` lines; `None` without a `state`.
pub fn parse_load(text: &str) -> Option<Load> {
    let mut l = Load::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let n = v.trim().parse().unwrap_or(0);
        match k.trim() {
            "state" => l.state = v.trim().to_string(),
            "part" => l.part = n,
            "parts" => l.parts = n,
            "bytes_done" => l.bytes_done = n,
            "bytes_total" => l.bytes_total = n,
            _ => {}
        }
    }
    (!l.state.is_empty()).then_some(l)
}

/// Still unpacking (or checking what to unpack): the start is moving, not
/// stuck (ADR 0015 addendum 2026-12-14).
pub fn load_busy(l: &Load) -> bool {
    matches!(l.state.as_str(), "checking" | "loading")
}

/// The loader's progress file as it is now.
pub fn load_now() -> Option<Load> {
    // The photo service's user may write it: never more than it needs.
    crate::read_small(Path::new(LOAD_STATUS), 4096)
        .ok()
        .and_then(|t| parse_load(&t))
}

/// How far the unpack is, 0–99 while it runs (100 only once it is done:
/// the last layer still has to be written when all bytes are counted).
pub fn load_percent(l: &Load) -> Option<u64> {
    let pct = |done: u64, total: u64| u128::from(done.min(total)) * 100 / u128::from(total);
    (l.bytes_total > 0)
        .then(|| u64::try_from(pct(l.bytes_done, l.bytes_total).min(99)).unwrap_or(99))
}

/// The sentence for a load in progress, `None` otherwise.
pub fn load_message(l: &Load) -> Option<String> {
    if l.state != "loading" {
        return None;
    }
    let once = "once after setup or an update";
    Some(match load_percent(l) {
        Some(p) => format!("Unpacking the photo service: {p}% done ({once})…"),
        None => format!("Unpacking the photo service ({once})…"),
    })
}

/// Why Immich is still starting, in one plain sentence (T21).
pub fn detail(seconds_starting: u64) -> String {
    if let Some(m) = load_now().and_then(|l| load_message(&l)) {
        return m;
    }
    if crate::pool::record().is_some() && !is_mount_point(DATA) {
        return "Waiting for the photo folder on the archive disk to be attached.".into();
    }
    if seconds_starting < 180 {
        "Starting the photo service…".into()
    } else {
        "Still starting: the first start sets up the photo database. This can take a few minutes more.".into()
    }
}

/// Phones and photos of the family account.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Family {
    /// Signed-in devices, without the console's own gallery (T33).
    pub devices: Vec<Device>,
    pub photos: u64,
}

/// One signed-in device: an Immich session of the family account.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Device {
    /// Immich's session id (for removing it).
    pub id: String,
    /// What Immich knows of it: the phone model or browser ("Pixel 8").
    pub name: String,
    /// "Android", "iOS", ...
    pub os: String,
    /// `phone`, `tablet` or `browser` (the console UI's icons).
    pub kind: &'static str,
    /// The Immich app's version; `None` for a browser.
    pub app_version: Option<String>,
    /// Last time Immich saw it (ISO 8601; Immich updates it about hourly).
    pub last_seen: String,
    /// The certificate serial of the paired phone that signed in, from the
    /// tag nginx adds to the sign-in ([`PAIRED_TAG`]); `None` for a sign-in
    /// without a paired phone's certificate (the Immich app in compatibility
    /// mode, a browser, or a phone signed in before the tag existed).
    pub pairing: Option<String>,
}

/// What nginx appends to the phone model a sign-in sends (`deviceModel`,
/// which Immich keeps as the session's name) when the request carries a
/// paired phone's certificate: ` #alp-<serial>` (ADR 0033 §17). nginx
/// drops a sent model that already holds the tag, so it cannot be copied.
pub const PAIRED_TAG: &str = "#alp-";

/// The name and pairing serial of a session's `deviceType`.
fn untag(name: &str) -> (String, Option<String>) {
    match name.rsplit_once(PAIRED_TAG) {
        Some((n, serial))
            if !serial.is_empty()
                && serial.len() <= 40
                && serial
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b)) =>
        {
            (n.trim().to_string(), Some(serial.to_string()))
        }
        _ => (name.to_string(), None),
    }
}

/// The devices among the family's Immich sessions (`GET
/// /admin/users/{id}/sessions`). Immich names a session from the request:
/// the app sends its model and OS, a browser its user agent. The console's
/// own gallery is Chromium on Linux, the only browser that can sign in
/// (port 443 serves no web UI), so Linux browser sessions are left out:
/// before T33 they made the console say "a phone is connected".
pub fn devices(sessions: &Value) -> Vec<Device> {
    let text = |v: &Value| v.as_str().unwrap_or("").trim().to_string();
    let mut v: Vec<Device> = sessions
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|x| {
            let os = text(&x["deviceOS"]);
            let app_version = Some(text(&x["appVersion"])).filter(|a| !a.is_empty());
            if app_version.is_none() && os.eq_ignore_ascii_case("linux") {
                return None;
            }
            let (name, pairing) = untag(&text(&x["deviceType"]));
            let low = format!("{name} {os}").to_lowercase();
            let kind = if app_version.is_none() {
                "browser"
            } else if low.contains("ipad") || low.contains("tablet") {
                "tablet"
            } else {
                "phone"
            };
            Some(Device {
                id: text(&x["id"]),
                name,
                os,
                kind,
                app_version,
                last_seen: text(&x["updatedAt"]),
                pairing,
            })
        })
        .collect();
    // Most recently seen first (ISO 8601 sorts as text).
    v.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
    v
}

/// Phone sessions not used for this long are removed (T63, security
/// review 2026-11-03, B3): a lost or sold phone does not stay signed in
/// for ever. Its owner signs in again with the ALP password.
pub const IDLE_SESSION_SECS: u64 = 60 * 24 * 3600;

/// Seconds since 1970 of an ISO 8601 UTC time as the photo service writes
/// it (`2026-10-28T10:00:00.000Z`); `None` for anything else.
pub fn unix_of_iso(t: &str) -> Option<u64> {
    let b = t.as_bytes();
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    if !t.ends_with('Z') {
        return None;
    }
    let n = |r: std::ops::Range<usize>| t.get(r)?.parse::<u64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (h, mi, s) = (n(11..13)?, n(14..16)?, n(17..19)?);
    if y < 1970 || !(1..=12).contains(&m) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    // A day that is in the calendar, and nothing but a fraction at the end.
    let last = match m {
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if !(1..=last).contains(&d) {
        return None;
    }
    let end = &t[19..t.len() - 1];
    let fraction = |f: &str| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit());
    if !end.is_empty() && !end.strip_prefix('.').is_some_and(fraction) {
        return None;
    }
    // Days from 1970-01-01 (the civil-date algorithm; March-based years).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2 / 400;
    let yoe = y2 - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = (era * 146_097 + doe).checked_sub(719_468)?;
    Some(days * 86_400 + h * 3600 + mi * 60 + s)
}

/// The ids of the sessions last seen more than `max_age` seconds before
/// `now` (unix seconds). A session without a readable time is kept.
pub fn idle_sessions(sessions: &Value, now: u64, max_age: u64) -> Vec<String> {
    sessions
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|x| {
            let seen = unix_of_iso(x["updatedAt"].as_str()?)?;
            let id = x["id"].as_str()?;
            (now.checked_sub(seen)? > max_age).then(|| id.to_string())
        })
        .collect()
}

/// Remove the family account's sessions idle for [`IDLE_SESSION_SECS`];
/// how many went. Each removal is written to the journal (never a token:
/// a session id is not a credential). The caller makes sure the clock can
/// be trusted: a clock that is months ahead would sign every phone out.
pub fn remove_idle_sessions(now: u64) -> Result<usize, Fail> {
    let k = Zeroizing::new(
        fs::read_to_string(key_path())
            .map_err(|_| failed("No phone is set up yet."))?
            .trim()
            .to_string(),
    );
    let Some(id) = family_id(&k)? else {
        return Ok(0);
    };
    let auth = api_key_header(&k);
    let sessions = sessions_of(&id, &auth)
        .ok_or_else(|| failed("The photo service did not list the signed-in devices."))?;
    let mut gone = 0;
    for sid in idle_sessions(&sessions, now, IDLE_SESSION_SECS) {
        match remove_device(&sid) {
            Ok(()) => {
                eprintln!(
                    "alpd: phone: a device not seen for 60 days was signed out (session {sid})"
                );
                gone += 1;
            }
            Err(e) => eprintln!(
                "alpd: phone: a device not seen for 60 days is still signed in: {}",
                e.message
            ),
        }
    }
    Ok(gone)
}

/// Addresses with an open connection to the phone app's port 443 now
/// (`ss -Htn state established '( sport = :443 )'`), sorted, without the
/// computer itself. Immich does not keep a device's address; while a phone
/// app is open it keeps a connection, so this shows which addresses use
/// ALPArchive at the moment (T33).
pub fn clients_now() -> Vec<String> {
    Command::new("ss")
        .args(["-Htn", "state", "established", "( sport = :443 )"])
        .output()
        .map(|o| clients_from_ss(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

/// The peer addresses in `ss -Htn state …` lines (Recv-Q Send-Q Local Peer).
pub fn clients_from_ss(text: &str) -> Vec<String> {
    let mut v: Vec<String> = text
        .lines()
        .filter_map(|l| l.split_whitespace().nth(3))
        .filter_map(|peer| peer.rsplit_once(':').map(|(a, _port)| a))
        .map(|a| a.trim_start_matches('[').trim_end_matches(']'))
        .map(|a| a.strip_prefix("::ffff:").unwrap_or(a).to_string())
        .filter(|a| a != "127.0.0.1" && a != "::1" && !a.is_empty())
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Sign one device out (T33): it must sign in again with the ALP password.
pub fn remove_device(id: &str) -> Result<(), Fail> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return Err(Fail::new(
            "phone.device_unknown",
            "This device is not known.",
        ));
    }
    as_family(|auth| {
        let r = call("DELETE", &format!("/sessions/{id}"), auth, None)?;
        match r.status {
            200..=299 => {
                crate::immich_restore::backup_again();
                Ok(())
            }
            400 | 404 => Err(Fail::new(
                "phone.device_unknown",
                "This device is not known.",
            )),
            s => Err(failed(format!(
                "The photo service did not sign the device out (answer {s})."
            ))),
        }
    })
}

pub(crate) fn failed(msg: impl Into<String>) -> Fail {
    Fail::new("immich.failed", msg)
}

pub(crate) fn random_bytes<const N: usize>() -> Result<Zeroizing<[u8; N]>, Fail> {
    let mut b = Zeroizing::new([0u8; N]);
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b[..]))
        .map_err(|e| failed(format!("No random numbers: {e}")))?;
    Ok(b)
}

/// A long random password for the admin account nobody types (its
/// password is thrown away; only the API key is kept).
pub(crate) fn admin_password() -> Result<Zeroizing<String>, Fail> {
    let b = random_bytes::<24>()?;
    Ok(Zeroizing::new(
        b.iter().map(|x| format!("{x:02x}")).collect(),
    ))
}

fn key_path() -> PathBuf {
    Path::new(SECRETS).join("admin-api-key")
}

pub(crate) fn write_secret(path: &Path, value: &str) -> Result<(), Fail> {
    let io = |e: std::io::Error| failed(format!("Could not store a secret: {e}"));
    let dir = path.parent().unwrap_or(Path::new("/"));
    fs::create_dir_all(dir).map_err(io)?;
    fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700)).map_err(io)?;
    crate::pool::write_atomic(path, value.as_bytes(), 0o600)
        .map_err(|e| failed(format!("Could not store a secret: {e}")))
}

/// A request's path for the log: words only, no id of a photo or a person.
fn without_ids(path: &str) -> String {
    path.split('?')
        .next()
        .unwrap_or_default()
        .split('/')
        .map(|p| {
            let word = p.bytes().all(|b| b.is_ascii_lowercase() || b == b'-');
            if word { p } else { "…" }
        })
        .collect::<Vec<_>>()
        .join("/")
}

pub(crate) fn call(
    method: &str,
    path: &str,
    auth: &str,
    body: Option<&Value>,
) -> Result<http::Response, Fail> {
    let auth = Some(auth.to_string()).filter(|a| !a.is_empty());
    call_with(method, path, auth.as_slice(), body)
}

fn call_with(
    method: &str,
    path: &str,
    headers: &[String],
    body: Option<&Value>,
) -> Result<http::Response, Fail> {
    let body = body.map(|b| b.to_string().into_bytes());
    let start = Instant::now();
    http::request(
        API,
        method,
        &format!("/api{path}"),
        headers,
        body.as_deref(),
    )
    .map_err(|e| {
        // Refused at once: not up yet. Later: it is up and too slow, which
        // the sentence for the person does not say.
        let secs = start.elapsed().as_secs();
        if secs > 0 {
            eprintln!(
                "alpd: photo service: no answer to {method} {} after {secs} s: {e}",
                without_ids(path)
            );
        }
        Fail::new(
            "immich.starting",
            "The photo service is still starting. Please wait a moment.",
        )
    })
}

/// The console's gallery (security review 2026-11-01, section 2): the web
/// gallery on its own local origin, served by nginx on this port, which
/// adds the family account's key itself (after asking alpd, see
/// `gallery/gate`). The browser never holds a credential of the photo
/// service.
pub const GALLERY_URL: &str = "http://127.0.0.1:8412/";

/// The family account's key for the gallery proxy; `None` until the family
/// account exists. Only letters, digits and `-_+/=` are passed on (it goes
/// into a request header).
pub fn family_key() -> Option<Zeroizing<String>> {
    let k = Zeroizing::new(
        fs::read_to_string(family_key_path())
            .ok()?
            .trim()
            .to_string(),
    );
    header_safe(&k).then_some(k)
}

/// The key of the gallery's live line alone (`/api/socket.io`), over which
/// the photo service tells the page what changed: without it the photo
/// editor says that it failed, and new photos do not show by themselves. The
/// photo service opens that line only for a key with every right, so this
/// one has them, and nginx adds it at that one address and nowhere else
/// (ADR 0076).
pub fn live_line_key() -> Option<Zeroizing<String>> {
    let k = Zeroizing::new(
        fs::read_to_string(live_line_path())
            .ok()?
            .trim()
            .to_string(),
    );
    header_safe(&k).then_some(k)
}

/// A key that can go into a request header as it is.
fn header_safe(k: &str) -> bool {
    !k.is_empty()
        && k.len() <= 128
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'+' | b'/' | b'='))
}

pub(crate) fn api_key_header(key: &str) -> String {
    format!("x-api-key: {key}")
}

/// The admin API key, creating the admin on first use. The admin's password
/// is random and thrown away: only the API key (on the archive) remains,
/// as in docs/contracts/api-access.md.
pub fn admin_key() -> Result<Zeroizing<String>, Fail> {
    // Never make a new owner while the old gallery is being brought back:
    // the restore needs a photo service that nobody has set up.
    if crate::immich_restore::pending() {
        return Err(Fail::new(
            "immich.starting",
            "Your gallery is being brought back from the backup disk. Please wait a moment.",
        ));
    }
    if let Ok(k) = fs::read_to_string(key_path()) {
        let k = Zeroizing::new(k.trim().to_string());
        let r = call("GET", "/users/me", &api_key_header(&k), None)?;
        if r.status == 200 {
            return Ok(k);
        }
        // Only "this key is not known" is a reason for a new one: an error
        // of the service says nothing about the key (K033-06).
        if !matches!(r.status, 401 | 403) {
            return Err(failed("The photo service gave an unexpected answer."));
        }
    }
    // Before anyone can own the gallery, so before the first photo.
    database_works()?;
    let password = admin_password()?;
    let r = call(
        "POST",
        "/auth/admin-sign-up",
        "",
        Some(&json!({"email": ADMIN_EMAIL, "name": "ALPArchive", "password": password.as_str()})),
    )?;
    if r.status == 400 && crate::immich_restore::has_owner() == Some(true) {
        // The owner exists but its password is gone: alpd's own sign-up
        // whose answer was lost (a slow first start passed the 30 s
        // timeout, trial 2026-12-09). The database is on this stick's
        // index, so the owner is ours: give it a new password and go on.
        crate::immich_restore::reset_admin_password(&password)?;
        return key_as_admin(&password);
    }
    if r.status != 201 {
        return Err(failed(
            "The photo service already has an owner that this stick does not know. Code for help: immich admin.",
        ));
    }
    key_as_admin(&password)
}

/// Sign in as the admin with `password`, make alpd's API key (older keys
/// of alpd are deleted: after a restore the index no longer has them) and
/// keep it in the index. The session is signed out again.
pub(crate) fn key_as_admin(password: &str) -> Result<Zeroizing<String>, Fail> {
    let key = signed_in(ADMIN_EMAIL, password, |bearer| {
        let old: Vec<String> = call("GET", "/api-keys", bearer, None)?
            .json()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter(|k| k["name"] == ADMIN_KEY_NAME)
            .filter_map(|k| k["id"].as_str().map(str::to_string))
            .collect();
        for id in old {
            let _ = call("DELETE", &format!("/api-keys/{id}"), bearer, None);
        }
        call(
            "POST",
            "/api-keys",
            bearer,
            Some(&json!({"name": ADMIN_KEY_NAME, "permissions": ["all"]})),
        )?
        .json()
        .and_then(|v| v["secret"].as_str().map(str::to_string))
        .map(Zeroizing::new)
        .ok_or_else(|| failed("The photo service did not give ALPArchive a key."))
    })?;
    write_secret(&key_path(), &key)?;
    Ok(key)
}

const ADMIN_KEY_NAME: &str = "alpd";

fn family_id(key: &str) -> Result<Option<String>, Fail> {
    let r = call("GET", "/admin/users", &api_key_header(key), None)?;
    let users = r
        .json()
        .ok_or_else(|| failed("The photo service gave an unexpected answer."))?;
    Ok(users.as_array().and_then(|a| {
        a.iter()
            .find(|u| u["email"] == FAMILY_EMAIL)
            .and_then(|u| u["id"].as_str().map(str::to_string))
    }))
}

/// The family account's API key (alpd's own calls as the family: delete,
/// trash). The family password itself is never kept (T23).
fn family_key_path() -> PathBuf {
    Path::new(SECRETS).join("family-api-key")
}

fn live_line_path() -> PathBuf {
    Path::new(SECRETS).join("family-live-line-key")
}

/// The family account's own password in the photo service: long, random,
/// made by alpd and shown to nobody. Phones have their own passwords, which
/// alpd checks before it signs them in with this one (ADR 0073). The ALP-OS
/// Password never goes to the photo service or to a phone.
fn family_password_file() -> PathBuf {
    Path::new(SECRETS).join("family-account-password")
}

/// Set once the family account has that password. The markers of the older
/// designs are not looked at, so an index from before gets it once.
fn family_marker() -> PathBuf {
    Path::new(SECRETS).join("family-has-own-password")
}

/// What older designs left: the family's own password (before T23), the one
/// phone password of all phones and its marker (0.2.89 to 0.3.5). Gone, an
/// older system that is started again makes a new one.
const OLD_FAMILY_FILES: [&str; 3] = [
    "family-password",
    "phone-password",
    "family-has-phone-password",
];

fn old_marker() -> PathBuf {
    Path::new(SECRETS).join("family-has-phone-password")
}

/// The family account is ready: phones can sign in, alpd has its key.
pub fn family_ready() -> bool {
    // An older system's marker: it ran here after a rollback and made one
    // password for all phones again.
    // Without the live line's key: made before 0.3.5.
    family_marker().exists()
        && family_key_path().exists()
        && live_line_path().exists()
        && !old_marker().exists()
}

/// The photo service refused the family account's password (its database
/// came back from a backup, or an older system changed it): set it again.
pub fn family_not_ready() {
    let _ = fs::remove_file(family_marker());
}

fn ensure_family_password() -> Result<Zeroizing<String>, Fail> {
    let kept = fs::read_to_string(family_password_file())
        .map(|s| Zeroizing::new(s.trim().to_string()))
        .unwrap_or_default();
    if !kept.is_empty() {
        return Ok(kept);
    }
    let p = admin_password()?;
    write_secret(&family_password_file(), &p)?;
    Ok(p)
}

/// Sign in as the family account for a phone whose own password was right.
/// `headers` tell the photo service which phone it is; its answer goes to
/// the phone as it is.
pub fn sign_in_phone(headers: &[String]) -> Result<http::Response, Fail> {
    let pw = ensure_family_password()?;
    call_with(
        "POST",
        "/auth/login",
        headers,
        Some(&json!({"email": FAMILY_EMAIL, "password": pw.as_str()})),
    )
}

/// End the sign-in that `token` belongs to.
pub fn sign_out_token(token: &Zeroizing<String>) {
    if header_safe(token) {
        let bearer = Zeroizing::new(format!("Authorization: Bearer {}", token.as_str()));
        let _ = call("POST", "/auth/logout", &bearer, Some(&json!({})));
    }
}

/// Sign in as `email`, run `f` with the bearer header, sign out.
fn signed_in<T>(email: &str, pw: &str, f: impl FnOnce(&str) -> Result<T, Fail>) -> Result<T, Fail> {
    let r = call(
        "POST",
        "/auth/login",
        "",
        Some(&json!({"email": email, "password": pw})),
    )?;
    let token = r
        .json()
        .and_then(|v| v["accessToken"].as_str().map(str::to_string))
        .map(Zeroizing::new)
        .ok_or_else(|| failed("The photo service did not let ALPArchive sign in."))?;
    let bearer = Zeroizing::new(format!("Authorization: Bearer {}", token.as_str()));
    let res = f(&bearer);
    let _ = call("POST", "/auth/logout", &bearer, Some(&json!({})));
    res
}

/// Make the family account, or give it its password. Then make alpd's own
/// key of it.
/// When the account already existed (the gallery came back on a new system,
/// ADR 0025) its phones stay signed in: they go on without pairing again
/// (ADR 0041). The ALP-OS Password is not an
/// argument on purpose: it never reaches the photo service.
pub fn set_family_password() -> Result<(), Fail> {
    let main = ensure_family_password()?;
    let main = main.as_str();
    let key = admin_key()?;
    // Before the password changes: after a power cut at any point below, an
    // older system must not believe that its own is still the right one.
    // Our own mark goes first: until the new keys are kept, this runs again.
    for mark in [family_marker(), old_marker()] {
        match fs::remove_file(&mark) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(failed(format!(
                    "The old mark of the phones' password could not be removed: {e}."
                )));
            }
            _ => crate::pool::sync_parent(&mark)
                .map_err(|e| failed(format!("Could not store a secret: {e}")))?,
        }
    }
    let auth = api_key_header(&key);
    let id = family_id(&key)?;
    let r = match id {
        Some(id) => call(
            "PUT",
            &format!("/admin/users/{id}"),
            &auth,
            Some(&json!({"password": main, "shouldChangePassword": false})),
        )?,
        None => call(
            "POST",
            "/admin/users",
            &auth,
            Some(&json!({
                "email": FAMILY_EMAIL, "name": "Family", "password": main,
                "shouldChangePassword": false, "notify": false
            })),
        )?,
    };
    if !(200..300).contains(&r.status) {
        return Err(failed(format!(
            "The photo service did not accept the family account (answer {}).",
            r.status
        )));
    }
    signed_in(FAMILY_EMAIL, main, |bearer| {
        let old: Vec<String> = call("GET", "/api-keys", bearer, None)?
            .json()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter(|k| k["name"] == FAMILY_KEY_NAME || k["name"] == LIVE_LINE_KEY_NAME)
            .filter_map(|k| k["id"].as_str().map(str::to_string))
            .collect();
        let new = |name: &str, rights: Value| {
            let r = call(
                "POST",
                "/api-keys",
                bearer,
                Some(&json!({"name": name, "permissions": rights})),
            )?;
            r.json()
                .and_then(|v| v["secret"].as_str().map(str::to_string))
                .map(Zeroizing::new)
                .ok_or_else(|| failed(key_refused(r.status, r.json().as_ref())))
        };
        write_secret(
            &family_key_path(),
            &new(FAMILY_KEY_NAME, json!(FAMILY_PERMISSIONS))?,
        )?;
        write_secret(&live_line_path(), &new(LIVE_LINE_KEY_NAME, json!(["all"]))?)?;
        // The old ones only now: at no moment is there no key that works.
        for id in old {
            let _ = call("DELETE", &format!("/api-keys/{id}"), bearer, None);
        }
        Ok(())
    })?;
    write_secret(&family_marker(), "1\n")?;
    for f in OLD_FAMILY_FILES {
        let _ = fs::remove_file(Path::new(SECRETS).join(f));
    }
    Ok(())
}

const FAMILY_KEY_NAME: &str = "alpd-family";
const LIVE_LINE_KEY_NAME: &str = "alpd-gallery-live";

/// Why the photo service gave no key, for alpd's log: its status and its
/// own error words (an error answer holds no secret; the key itself only
/// comes in a successful answer, which never reaches here).
fn key_refused(status: u16, body: Option<&Value>) -> String {
    // Immich's validation errors come as a list of messages.
    let said = body
        .map(|v| match &v["message"] {
            Value::String(s) => s.clone(),
            Value::Array(a) => a
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("; "),
            _ => v["error"].as_str().unwrap_or("").to_string(),
        })
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect::<String>();
    format!("The photo service did not give ALPArchive a key (answer {status}: {said}).")
}

/// What the family key may do (audit 0.2.89, review H2). The gallery pages
/// in the console reach the photo service with this key, so a script in
/// those pages holds exactly these rights: viewing, organising and uploading
/// photos, and nothing that makes another credential or a public link
/// (API keys, sessions beyond ending one, shared links, partners, PIN codes,
/// administration, libraries, jobs, queues, backups, system settings,
/// licences, workflows, plugins). Names from Immich v3.3.3
/// (server/src/enum.ts, `Permission`, copied to `immich-permissions.txt`
/// and checked by a unit test): one name the photo service does not know
/// makes it refuse the whole key (answer 400), and then the family account
/// never gets its password (CI 2026-12-12 to 12-15: `asset.create`,
/// commented out in that enum; uploads need `asset.upload`).
/// `session.delete` stays because alpd itself signs a phone out with this key.
pub(crate) const FAMILY_PERMISSIONS: &[&str] = &[
    "activity.create",
    "activity.delete",
    "activity.read",
    "activity.statistics",
    "activity.update",
    "album.create",
    "album.delete",
    "album.download",
    "album.read",
    "album.statistics",
    "album.update",
    "albumAsset.create",
    "albumAsset.delete",
    "archive.read",
    "asset.copy",
    "asset.delete",
    "asset.derive",
    "asset.download",
    "asset.edit.create",
    "asset.edit.delete",
    "asset.edit.get",
    "asset.read",
    "asset.statistics",
    "asset.update",
    "asset.upload",
    "asset.view",
    "assetFile.download",
    "assetFile.read",
    "duplicate.read",
    "face.create",
    "face.delete",
    "face.read",
    "face.update",
    "folder.read",
    "map.read",
    "map.search",
    "memory.create",
    "memory.delete",
    "memory.read",
    "memory.statistics",
    "memory.update",
    "memoryAsset.create",
    "memoryAsset.delete",
    "notification.delete",
    "notification.read",
    "notification.update",
    "person.create",
    "person.delete",
    "person.merge",
    "person.read",
    "person.reassign",
    "person.statistics",
    "person.update",
    "server.about",
    "server.statistics",
    "server.storage",
    "session.delete",
    "stack.create",
    "stack.delete",
    "stack.read",
    "stack.update",
    "tag.asset",
    "tag.create",
    "tag.delete",
    "tag.read",
    "tag.update",
    "timeline.download",
    "timeline.read",
    "user.read",
    "userConfig.read",
    "userOnboarding.delete",
    "userOnboarding.read",
    "userOnboarding.update",
    "userPreference.read",
    "userPreference.update",
    "userProfileImage.read",
    "sync.stream",
];

/// Where the device's CA and nginx's certificate live: in the encrypted
/// index (ADR 0015), made by `/usr/lib/alp/alp-live-tls`.
pub const TLS_DIR: &str = "/var/lib/alp-index/alp/tls";
/// The certificate maker (image/extra/usr/lib/alp/alp-live-tls).
pub const TLS_TOOL: &str = "/usr/lib/alp/alp-live-tls";

/// SHA-256 fingerprint of the device's CA certificate (the one phones
/// install), `AB:CD:…`, if made.
pub fn certificate_sha256() -> Option<String> {
    fs::read_to_string(Path::new(TLS_DIR).join("ca.sha256"))
        .ok()
        .and_then(|s| fingerprint(&s))
}

/// A SHA-256 fingerprint as `openssl x509 -fingerprint` writes it
/// (32 colon-separated hex pairs), upper case; `None` for anything else.
pub fn fingerprint(s: &str) -> Option<String> {
    let s = s.trim();
    let s = s
        .rsplit_once('=')
        .map_or(s, |(_, v)| v)
        .to_ascii_uppercase();
    let pairs: Vec<&str> = s.split(':').collect();
    (pairs.len() == 32
        && pairs
            .iter()
            .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit())))
    .then_some(s)
}

/// The LAN certificate must name every one of `addresses` (the phone
/// connects to them), and nginx must really send it: see [`crate::tls`].
pub fn certificate_for(addresses: &[String]) -> Result<(), crate::tls::NotServed> {
    crate::tls::ensure(addresses)
}

/// Run `f` as the family account (its photos are the gallery's): with
/// its API key, or (an index from before T23) by signing in with the old
/// family password.
fn as_family<T>(f: impl FnOnce(&str) -> Result<T, Fail>) -> Result<T, Fail> {
    if let Ok(k) = fs::read_to_string(family_key_path()) {
        let k = Zeroizing::new(k.trim().to_string());
        return f(&api_key_header(&k));
    }
    let pw = Zeroizing::new(
        fs::read_to_string(Path::new(SECRETS).join(OLD_FAMILY_FILES[0]))
            .map_err(|_| failed("No phone is set up yet."))?
            .trim()
            .to_string(),
    );
    signed_in(FAMILY_EMAIL, &pw, f)
}

/// The gallery's photos and videos for our own list (`gallerylist`): the
/// photo service's search, with the family's key.
pub fn search_assets(q: &Value) -> Result<Value, String> {
    let k = family_key().ok_or("the gallery is not set up yet")?;
    let r = call("POST", "/search/metadata", &api_key_header(&k), Some(q))
        .map_err(|f| f.message.clone())?;
    r.json().filter(|_| r.status == 200).ok_or(format!(
        "the photo service did not search (answer {})",
        r.status
    ))
}

/// How many photos and videos the gallery shows.
pub fn asset_count() -> Option<u64> {
    let k = family_key()?;
    ["timeline", "archive"]
        .iter()
        .map(|v| {
            let r = call(
                "GET",
                &format!("/assets/statistics?isTrashed=false&visibility={v}"),
                &api_key_header(&k),
                None,
            )
            .ok()?;
            r.json().filter(|_| r.status == 200)?["total"].as_u64()
        })
        .sum()
}

/// Name and place in the store of one photo or video, for Export.
pub fn asset_file(id: &str) -> Option<(String, PathBuf)> {
    let id = safe_id(&json!(id))?;
    let k = family_key()?;
    let r = call("GET", &format!("/assets/{id}"), &api_key_header(&k), None).ok()?;
    let v = r.json().filter(|_| r.status == 200)?;
    Some((
        v["originalFileName"].as_str()?.to_string(),
        crate::gallerylist::in_store(&v["originalPath"])?,
    ))
}

/// Is this photo or video in the gallery now, not in its bin and not hidden?
/// `None`: the photo service gives no answer.
pub fn asset_shown(id: &str) -> Option<bool> {
    let id = safe_id(&json!(id))?;
    let k = family_key()?;
    let r = call("GET", &format!("/assets/{id}"), &api_key_header(&k), None).ok()?;
    match r.status {
        200 => r.json().map(|v| {
            v["isTrashed"] == false
                && matches!(v["visibility"].as_str(), Some("timeline" | "archive"))
        }),
        // Deleted since the list was made.
        400 | 404 => Some(false),
        _ => None,
    }
}

/// What the large preview's information panel shows of one photo or video
/// (demo 0.35): its size in pixels, how long a video is, the camera and
/// the place, as the photo service read them. Text anyone could have
/// written: the screen shows it as plain text only.
pub fn asset_facts(id: &str) -> Option<Value> {
    let id = safe_id(&json!(id))?;
    let k = family_key()?;
    let r = call("GET", &format!("/assets/{id}"), &api_key_header(&k), None).ok()?;
    let v = r.json().filter(|_| r.status == 200)?;
    Some(facts_of(&v))
}

/// [`asset_facts`] from the photo service's answer.
fn facts_of(v: &Value) -> Value {
    let e = &v["exifInfo"];
    let text = |x: &Value| {
        x.as_str()
            .map(|s| s.trim().chars().take(80).collect::<String>())
            .filter(|s| !s.is_empty())
    };
    let (mut w, mut h) = (e["exifImageWidth"].as_u64(), e["exifImageHeight"].as_u64());
    // Turned on its side by the camera.
    let turned = match &e["orientation"] {
        Value::String(o) => matches!(o.as_str(), "5" | "6" | "7" | "8"),
        o => matches!(o.as_u64(), Some(5..=8)),
    };
    if turned {
        std::mem::swap(&mut w, &mut h);
    }
    // "0:01:35.000000"; photos say 0.
    let seconds = v["duration"].as_str().and_then(|d| {
        let mut s = 0.0;
        for part in d.split(':') {
            s = s * 60.0 + part.parse::<f64>().ok()?;
        }
        (s > 0.0).then_some(s)
    });
    let camera = crate::layout::camera_name(e["make"].as_str(), e["model"].as_str());
    json!({
        "width": w, "height": h, "seconds": seconds, "camera": camera,
        "f_number": e["fNumber"].as_f64(), "exposure": text(&e["exposureTime"]),
        "iso": e["iso"].as_u64(), "city": text(&e["city"]), "state": text(&e["state"]),
        "country": text(&e["country"]),
    })
}

/// A photo or a picture of a video, as large as a screen: what it is and
/// its bytes. The photo service made it, so also of HEIC and RAW.
pub fn asset_preview(id: &str) -> Result<(&'static str, Vec<u8>), Fail> {
    asset_picture(id, "preview")
}

/// The photo service's small picture of `id` for a grid (about 250 pixels),
/// or its preview when the small one is WebP, which the screen may have no
/// reader for.
pub fn asset_small(id: &str) -> Result<(&'static str, Vec<u8>), Fail> {
    match asset_picture(id, "thumbnail") {
        Ok((kind, body)) if kind != "image/webp" => Ok((kind, body)),
        _ => asset_picture(id, "preview"),
    }
}

fn asset_picture(id: &str, size: &str) -> Result<(&'static str, Vec<u8>), Fail> {
    let id = safe_id(&json!(id)).ok_or_else(|| failed("not an id"))?;
    let k = family_key().ok_or_else(|| failed("the gallery is not set up yet"))?;
    let r = call(
        "GET",
        &format!("/assets/{id}/thumbnail?size={size}"),
        &api_key_header(&k),
        None,
    )?;
    let kind = match r.body.get(..12) {
        Some([0xff, 0xd8, 0xff, ..]) => "image/jpeg",
        Some([0x89, b'P', b'N', b'G', ..]) => "image/png",
        Some([b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P']) => "image/webp",
        _ => "",
    };
    if r.status == 200 && !kind.is_empty() {
        Ok((kind, r.body))
    } else {
        Err(failed(format!("no preview (answer {})", r.status)))
    }
}

/// Move the family's photos `ids` to Immich's trash (kept 160 days, immich.json).
pub fn trash_assets(ids: &[String]) -> Result<usize, Fail> {
    as_family(|auth| {
        let r = call(
            "DELETE",
            "/assets",
            auth,
            Some(&json!({"ids": ids, "force": false})),
        )?;
        if (200..300).contains(&r.status) {
            Ok(ids.len())
        } else {
            Err(failed(format!(
                "The photo service did not delete them (answer {}).",
                r.status
            )))
        }
    })
}

/// What the photo service has of one asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    /// Its SHA-1, hex.
    pub sum: String,
    /// The id of the moving half of a live photo.
    pub live: Option<String>,
}

/// `Ok(None)`: it does not have it (any more).
pub fn asset(id: &str) -> Result<Option<Asset>, Fail> {
    let id = safe_id(&json!(id)).ok_or_else(|| failed("not an id"))?;
    as_family(|auth| {
        let r = call("GET", &format!("/assets/{id}"), auth, None)?;
        if not_there(&r) {
            return Ok(None);
        }
        let v = r
            .json()
            .filter(|_| r.status == 200)
            .ok_or_else(|| failed(format!("The photo service did not answer ({}).", r.status)))?;
        // An id it has but we cannot read is not "no moving half".
        let live = match &v["livePhotoVideoId"] {
            Value::Null => None,
            l => Some(safe_id(l).ok_or_else(|| failed("not an id"))?),
        };
        Ok(Some(Asset {
            sum: v["checksum"].as_str().and_then(hex_of).unwrap_or_default(),
            live,
        }))
    })
}

/// What the photo service has of one item of an imported or uploaded file.
#[derive(Debug, Clone)]
pub struct Item {
    /// Its file in the archive's folders, when it is one of those.
    pub at: Option<PathBuf>,
    /// In the recycle bin because someone deleted it: not because the
    /// service lost sight of its file.
    pub trashed: bool,
    pub live: Option<String>,
}

/// `Ok(None)`: it does not have it (any more). See [`asset`].
pub fn item(id: &str) -> Result<Option<Item>, Fail> {
    let id = safe_id(&json!(id)).ok_or_else(|| failed("not an id"))?;
    as_family(|auth| {
        let r = call("GET", &format!("/assets/{id}"), auth, None)?;
        if not_there(&r) {
            return Ok(None);
        }
        let v = r
            .json()
            .filter(|_| r.status == 200)
            .ok_or_else(|| failed(format!("The photo service did not answer ({}).", r.status)))?;
        Ok(Some(Item {
            at: crate::gallerylist::imported(&v["originalPath"]),
            trashed: v["isTrashed"] == true && v["isOffline"] != true,
            live: safe_id(&v["livePhotoVideoId"]),
        }))
    })
}

/// The search for `id` if it was put in the bin after the second `after`
/// (with a second to spare) and not later than `now`.
fn binned_query(id: &str, after: i64, now: i64) -> Value {
    let iso = |t: i64| {
        let s = t.rem_euclid(86_400);
        format!(
            "{}T{:02}:{:02}:{:02}.000Z",
            crate::importjob::day_of(t).day_folder(),
            s / 3600,
            s / 60 % 60,
            s % 60
        )
    };
    json!({"filter": {"id": {"eq": id},
        "trashedAt": {"gt": iso(after + 2), "lte": iso(now)}}, "size": 1})
}

/// Was `id` put in the recycle bin after the second `after`? A time that is
/// not yet (a wrong clock) says no. The answers have no time of deletion, so
/// the service compares: its `trashedAt` filter is the column `deletedAt`
/// (v3.3.3 `server/src/utils/database.ts`).
pub fn binned_after(id: &str, after: i64) -> Result<bool, Fail> {
    let id = safe_id(&json!(id)).ok_or_else(|| failed("not an id"))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    as_family(|auth| {
        let q = binned_query(&id, after, now);
        let r = call("POST", "/search/metadata", auth, Some(&q))?;
        let v = r
            .json()
            .filter(|_| r.status == 200)
            .ok_or_else(|| failed(format!("no time of deletion (answer {})", r.status)))?;
        Ok(v["assets"]["items"]
            .as_array()
            .is_some_and(|a| a.iter().any(|a| a["id"] == id.as_str())))
    })
}

/// Every id in the family's recycle bin. VERIFY as at [`trash_list`].
pub fn binned() -> Result<Vec<String>, Fail> {
    as_family(|auth| {
        let mut out = Vec::new();
        let mut cursor = Value::Null;
        for _ in 0..4000 {
            let mut q = json!({"filter": {"trashedAt": {"ne": null}}, "size": 250});
            if !cursor.is_null() {
                q["cursor"] = cursor.take();
            }
            let r = call("POST", "/search/metadata", auth, Some(&q))?;
            let v = r
                .json()
                .filter(|_| r.status == 200)
                .ok_or_else(|| failed(format!("no trash list (answer {})", r.status)))?;
            let items = v["assets"]["items"].as_array().cloned().unwrap_or_default();
            out.extend(
                items
                    .iter()
                    .filter(|a| a["isTrashed"] == true && a["isOffline"] != true)
                    .filter_map(|a| safe_id(&a["id"])),
            );
            cursor = v["assets"]["nextCursor"].clone();
            if cursor.is_null() || items.is_empty() {
                return Ok(out);
            }
        }
        Err(failed("The recycle bin is too large to read."))
    })
}

/// The hex of a checksum in Base64.
fn hex_of(b: &str) -> Option<String> {
    let (mut out, mut bits, mut n) = (String::new(), 0u32, 0);
    for c in b.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(v);
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push_str(&format!("{:02x}", bits >> n & 0xff));
        }
    }
    Some(out)
}

/// The photo service's own word that it has no such asset: 404, or its 400
/// for an id it has no access to. Not a refused sign-in or too many asks.
fn not_there(r: &http::Response) -> bool {
    r.status == 404
        || (r.status == 400
            && r.json().is_some_and(|v| {
                v["message"]
                    .as_str()
                    .is_some_and(|m| m.starts_with("Not found or no asset"))
            }))
}

/// Delete these assets for good, not to the trash, with their pictures and
/// everything the photo service knows about them (its jobs do that a moment
/// later). Ids it does not know any more are no error.
pub fn delete_assets(ids: &[String]) -> Result<(), Fail> {
    let ids: Vec<&String> = ids
        .iter()
        .filter(|i| safe_id(&json!(i)).is_some())
        .collect();
    as_family(|auth| {
        for some in ids.chunks(500) {
            let r = call(
                "DELETE",
                "/assets",
                auth,
                Some(&json!({"ids": some, "force": true})),
            )?;
            if (200..300).contains(&r.status) {
                continue;
            }
            // One id that is gone already makes it refuse them all.
            for id in some {
                let there = call("GET", &format!("/assets/{id}"), auth, None)?;
                if there.status == 200 {
                    let r = call(
                        "DELETE",
                        "/assets",
                        auth,
                        Some(&json!({"ids": [id], "force": true})),
                    )?;
                    if !(200..300).contains(&r.status) {
                        return Err(failed(format!(
                            "The photo service did not delete a photo (answer {}).",
                            r.status
                        )));
                    }
                } else if !not_there(&there) {
                    return Err(failed(format!(
                        "The photo service did not answer (answer {}).",
                        there.status
                    )));
                }
            }
        }
        Ok(())
    })
}

/// Which of these files (SHA-1, hex) the gallery has: the sum and the id.
pub fn have(sums: &[String]) -> Result<Vec<(String, String)>, Fail> {
    as_family(|auth| {
        let mut ids = Vec::new();
        for some in sums.chunks(500) {
            let ask: Vec<Value> = some
                .iter()
                .map(|s| json!({"id": s, "checksum": s}))
                .collect();
            let r = call(
                "POST",
                "/assets/bulk-upload-check",
                auth,
                Some(&json!({"assets": ask})),
            )?;
            let v = r
                .json()
                .filter(|_| (200..300).contains(&r.status))
                .ok_or_else(|| failed("The photo service did not answer."))?;
            ids.extend(
                v["results"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|x| x["action"] == "reject" && x["isTrashed"] != true)
                    .filter_map(|x| Some((x["id"].as_str()?.to_string(), safe_id(&x["assetId"])?))),
            );
        }
        Ok(ids)
    })
}

/// How many photos and videos are in the family's trash (Settings >
/// Advanced > Photo trash, demo 0.31).
pub fn trash_count() -> Result<u64, Fail> {
    as_family(|auth| {
        let r = call("GET", "/assets/statistics?isTrashed=true", auth, None)?;
        r.json()
            .filter(|_| r.status == 200)
            .and_then(|v| v["total"].as_u64())
            .ok_or_else(|| failed(format!("no trash count (answer {})", r.status)))
    })
}

/// Empty the family's trash for good.
pub fn empty_trash() -> Result<(), Fail> {
    as_family(|auth| {
        let r = call("POST", "/trash/empty", auth, Some(&json!({})))?;
        if (200..300).contains(&r.status) {
            Ok(())
        } else {
            Err(failed(format!(
                "The photo service did not empty the trash (answer {}).",
                r.status
            )))
        }
    })
}

/// How long the photo service keeps what is in its trash
/// (`trash.days` in immich.json).
pub const TRASH_DAYS: i64 = 160;

/// The same while the clock may be wrong: none of it is old enough.
const TRASH_WAITS: i64 = 36_500;

/// The photo service's settings with the trash kept for `days`.
fn with_trash_days(settings: &str, days: i64) -> Option<String> {
    let after = |from: usize, what: &str| {
        let at = settings.get(from..)?.find(what)?;
        Some(from + at + what.len())
    };
    let at = after(after(0, "\"trash\"")?, "\"days\":")?;
    let (before, rest) = settings.split_at(at);
    let number = rest.trim_start();
    let end = number.find(|c: char| !c.is_ascii_digit())?;
    (end > 0).then(|| format!("{before} {days}{}", &number[end..]))
}

/// Whether two settings differ in nothing that needs a restart: how long the
/// trash is kept is read anew every night (asset.service.ts of v3.3.3,
/// `handleAssetDeletionCheck`).
pub fn same_settings(a: &str, b: &str) -> bool {
    a == b || {
        let a = with_trash_days(a, TRASH_DAYS);
        a.is_some() && a == with_trash_days(b, TRASH_DAYS)
    }
}

/// Every night the photo service removes what was in its trash for
/// [`TRASH_DAYS`], by this computer's clock. While that one may be wrong
/// (`waits`) it keeps everything.
pub fn trash_waits(waits: bool) {
    let days = if waits { TRASH_WAITS } else { TRASH_DAYS };
    if let Err(e) = keep_trash(Path::new(SETTINGS), days) {
        eprintln!("alpd: photo service: how long its trash is kept: {e}");
    }
}

/// Written in place: the server's container holds this very file.
fn keep_trash(at: &Path, days: i64) -> Result<(), String> {
    let Ok(had) = fs::read_to_string(at) else {
        return Ok(()); // the photo service was not started yet
    };
    let text = with_trash_days(&had, days).ok_or("not in the settings")?;
    if text == had {
        return Ok(());
    }
    let io = |e: std::io::Error| e.to_string();
    let mut f = fs::OpenOptions::new().write(true).open(at).map_err(io)?;
    f.write_all(text.as_bytes()).map_err(io)?;
    f.set_len(text.len() as u64).map_err(io)
}

/// The most the recycle bin lists at once (Files, demo 0.38).
pub const TRASH_LIST_MAX: usize = 2000;

/// What is in the family's trash, newest first, for the recycle bin in
/// Files (demo 0.38): `{id, name, kind, size_bytes, device, days_left}`
/// each, at most [`TRASH_LIST_MAX`]. Names and devices are text anyone
/// could have written: the screen shows them as plain text only.
///
/// The search filter `trashedAt` and its `ne` test are in the v3.3.3
/// OpenAPI file (`SearchFilter`, `DateFilterNullable`). The answer has no
/// time of deletion, so `days_left` counts from `updatedAt`, which moving
/// to the trash sets. VERIFY on a real server that the search lists
/// trashed photos with this filter and that `updatedAt` is the time of
/// deletion.
pub fn trash_list() -> Result<Vec<Value>, Fail> {
    let today = days_now();
    let out = as_family(|auth| {
        let mut out = Vec::new();
        let mut cursor = Value::Null;
        // At most 10 pages (review 2026-12-24): if the filter were ignored,
        // the loop would otherwise walk the whole library in one request.
        for _ in 0..10 {
            if out.len() >= TRASH_LIST_MAX {
                break;
            }
            let mut q = json!({"filter": {"trashedAt": {"ne": null}}, "size": 250,
                "withExif": true, "orderBy": {"field": "fileCreatedAt", "direction": "desc"}});
            if !cursor.is_null() {
                q["cursor"] = cursor.take();
            }
            let r = call("POST", "/search/metadata", auth, Some(&q))?;
            let v = r
                .json()
                .filter(|_| r.status == 200)
                .ok_or_else(|| failed(format!("no trash list (answer {})", r.status)))?;
            let items = v["assets"]["items"].as_array().cloned().unwrap_or_default();
            out.extend(items.iter().filter_map(|a| trashed(a, today)));
            cursor = v["assets"]["nextCursor"].clone();
            if cursor.is_null() || items.is_empty() {
                break;
            }
        }
        out.truncate(TRASH_LIST_MAX);
        Ok(out)
    })?;
    listed(out, trash_count)
}

/// An empty list while the service counts photos in its trash means the
/// search did not see them: that is an error, never "the bin is empty".
fn listed(out: Vec<Value>, count: impl FnOnce() -> Result<u64, Fail>) -> Result<Vec<Value>, Fail> {
    if out.is_empty() && count()? > 0 {
        return Err(failed("no trash list (the trash is not empty)"));
    }
    Ok(out)
}

/// One line of [`trash_list`]; `None` for what is not in the trash or is
/// the moving half of a live photo (restored with its photo).
fn trashed(a: &Value, today: i64) -> Option<Value> {
    if a["isTrashed"] != true || a["visibility"] == "hidden" {
        return None;
    }
    let id = safe_id(&a["id"])?;
    let e = &a["exifInfo"];
    let since = a["updatedAt"]
        .as_str()
        .and_then(day_number)
        .unwrap_or(today);
    Some(json!({
        "id": id,
        "name": a["originalFileName"].as_str().unwrap_or("?"),
        "kind": if a["type"] == "VIDEO" { "video" } else { "photo" },
        "size_bytes": e["fileSizeInByte"].as_u64().unwrap_or(0),
        "device": crate::layout::camera_name(e["make"].as_str(), e["model"].as_str())
            .unwrap_or_default(),
        "days_left": (TRASH_DAYS - (today - since)).clamp(0, TRASH_DAYS),
    }))
}

/// Days since 1970-01-01 of an RFC 3339 time (`YYYY-MM-DD…`), the inverse
/// of `live::utc` (days-from-civil, Howard Hinnant's public-domain
/// algorithm).
fn day_number(t: &str) -> Option<i64> {
    let n = |r: std::ops::Range<usize>| t.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

fn days_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| (d.as_secs() / 86_400) as i64)
}

/// Put the family's photos `ids` back from the trash where they were
/// (`POST /trash/restore/assets`, `BulkIdsDto`, in the v3.3.3 OpenAPI
/// file).
pub fn restore_assets(ids: &[String]) -> Result<(), Fail> {
    as_family(|auth| {
        let r = call(
            "POST",
            "/trash/restore/assets",
            auth,
            Some(&json!({"ids": ids})),
        )?;
        if (200..300).contains(&r.status) {
            Ok(())
        } else {
            Err(failed(format!(
                "The photo service did not restore them (answer {}).",
                r.status
            )))
        }
    })
}

/// Phones logged in and photos kept, for the status screen. `None` until
/// the family account exists.
pub fn family() -> Option<Family> {
    let k = Zeroizing::new(fs::read_to_string(key_path()).ok()?.trim().to_string());
    let id = family_id(&k).ok()??;
    let auth = api_key_header(&k);
    let devices = family_devices(&id, &auth)?;
    // No number is not 0 photos: the whole answer waits.
    let photos = photos_of(&id, &auth)?;
    Some(Family { devices, photos })
}

fn photos_of(id: &str, auth: &str) -> Option<u64> {
    call("GET", &format!("/admin/users/{id}/statistics"), auth, None)
        .ok()
        .filter(|r| r.status == 200)?
        .json()?["total"]
        .as_u64()
}

/// How many photos and videos the gallery holds. `None` when the photo
/// service does not say (not set up, not answering).
pub fn photos_kept() -> Option<u64> {
    let k = Zeroizing::new(fs::read_to_string(key_path()).ok()?.trim().to_string());
    let id = family_id(&k).ok()??;
    photos_of(&id, &api_key_header(&k))
}

/// The phones signed in to the family's gallery without pairing, by the
/// model they say. `None`: the photo service does not tell.
pub fn unpaired_phones() -> Option<Vec<String>> {
    let k = Zeroizing::new(fs::read_to_string(key_path()).ok()?.trim().to_string());
    let Some(id) = family_id(&k).ok()? else {
        return Some(Vec::new());
    };
    let all = family_devices(&id, &api_key_header(&k))?;
    Some(
        all.into_iter()
            .filter(|d| d.kind != "browser" && d.pairing.is_none())
            .map(|d| d.name)
            .collect(),
    )
}

/// The phone whose request has these headers, by the model it said when it
/// signed in. Its sign-in is in them: they are only sent on.
pub fn sender(headers: &[String]) -> Option<String> {
    let v = call_with("GET", "/sessions", headers, None).ok()?;
    let v = v.json().filter(|_| v.status == 200)?;
    let mine: Vec<&Value> = (v.as_array()?.iter())
        .filter(|s| s["current"] == true)
        .collect();
    devices(&json!(mine))
        .into_iter()
        .map(|d| d.name)
        .find(|n| !n.is_empty())
}

/// The list of an account's sign-ins, never something else (an error).
fn sessions_of(id: &str, auth: &str) -> Option<Value> {
    call("GET", &format!("/admin/users/{id}/sessions"), auth, None)
        .ok()
        .filter(|r| r.status == 200)?
        .json()
        .filter(Value::is_array)
}

fn family_devices(id: &str, auth: &str) -> Option<Vec<Device>> {
    let sessions = sessions_of(id, auth)?;
    Some(devices(&sessions))
}

/// Signs out the photo-service sign-ins of a removed pairing (ADR 0033
/// §17), so the phone leaves the list as one. nginx refuses its certificate
/// already: a sign-in that stays (photo service down) is only a row the
/// owner can remove by hand.
pub fn sign_out_pairing(serial: &str) {
    sign_out_pairings(&[serial]);
}

fn sign_out_pairings(serials: &[&str]) {
    let Ok(k) = fs::read_to_string(key_path()).map(|k| Zeroizing::new(k.trim().to_string())) else {
        return;
    };
    let Some(id) = family_id(&k).ok().flatten() else {
        return;
    };
    let mine = family_devices(&id, &api_key_header(&k))
        .unwrap_or_default()
        .into_iter()
        .filter(|d| d.pairing.as_deref().is_some_and(|p| serials.contains(&p)));
    for d in mine {
        if let Err(e) = remove_device(&d.id) {
            eprintln!(
                "alpd: pairing: a sign-in of the removed phone stayed: {}",
                e.key
            );
        }
    }
}

/// Signs out what a phone that was removed is still signed in with: the
/// gallery's database may have come back from a backup made before the
/// phone was removed (ADR 0041).
pub fn sign_out_removed() {
    let all = crate::pairing::devices();
    let gone: Vec<&str> = all
        .iter()
        .filter(|d| d.revoked)
        .map(|d| d.serial.as_str())
        .collect();
    if !gone.is_empty() {
        sign_out_pairings(&gone);
    }
}

/// Mount points listed in `/proc/self/mountinfo` text (field 5, with the
/// kernel's octal escapes such as `\040` for a space undone).
pub fn mount_points(mountinfo: &str) -> Vec<String> {
    mountinfo
        .lines()
        .filter_map(|l| l.split_whitespace().nth(4))
        .map(unescape_mount)
        .collect()
}

pub(crate) fn unescape_mount(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 3 < b.len()
            && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c))
        {
            out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_mount_point(path: &str) -> bool {
    crate::mountinfo().is_ok_and(|m| mount_points(&m).iter().any(|p| p == path))
}

/// The database password file the Quadlet units read (`EnvironmentFile=`):
/// Postgres takes `POSTGRES_PASSWORD` at its first start, the server
/// `DB_PASSWORD` every time; both are the same random hex string.
pub fn db_env(password: &str) -> String {
    format!("DB_PASSWORD={password}\nPOSTGRES_PASSWORD={password}\n")
}

/// open(2) flags (x86-64).
const O_DIRECTORY: i32 = 0o200_000;
const O_NOFOLLOW: i32 = 0o400_000;

/// A folder with this mode, owned by `uid:gid` when it is new (or always,
/// with `force_owner`). Existing folders keep the owner a container gave
/// them (Postgres and valkey change their own data folder's owner).
fn ensure_dir(path: &Path, mode: u32, uid: u32, gid: u32, force_owner: bool) -> Result<(), String> {
    let io = |e: std::io::Error| format!("{}: {e}", path.display());
    // A link in place of a folder (a prepared backup disk) would make
    // root change the owner of, or mount, whatever it points to.
    if is_link(path) {
        return Err(format!("{}: is a link, not a folder", path.display()));
    }
    let new = !path.exists();
    if new {
        fs::create_dir_all(path).map_err(io)?;
    }
    // Opened as a folder that is no link, and changed through that: the
    // photo service's user could put a link in its place meanwhile. Also
    // when nothing is changed: a file in its place is told here.
    let dir = fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_DIRECTORY | O_NOFOLLOW)
        .open(path)
        .map_err(io)?;
    if new || force_owner {
        let m = dir.metadata().map_err(io)?;
        if (m.uid(), m.gid()) != (uid, gid) {
            // exFAT and NTFS have no per-file owners: the archive disk is
            // mounted with uid=50000 (ADR 0014), so a refused chown there
            // is fine as long as the folder already shows that owner.
            if let Err(e) = std::os::unix::fs::fchown(&dir, Some(uid), Some(gid))
                && m.uid() != uid
            {
                return Err(io(e));
            }
        }
        if dir.metadata().map_err(io)?.mode() & 0o7777 != mode {
            // exFAT and NTFS have none: the service may work all the same.
            if let Err(e) = dir.set_permissions(fs::Permissions::from_mode(mode)) {
                eprintln!("ALP-OS Live: {}: its rights stay: {e}", path.display());
            }
        }
    }
    Ok(())
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

fn bind(src: &str, dst: &str) -> Result<(), String> {
    // Another archive's folder that stayed there is taken away first.
    if crate::pool::shown_already(src, dst)? {
        return Ok(());
    }
    let out = Command::new("mount")
        .args(["--bind", src, dst])
        .output()
        .map_err(|e| format!("mount: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "mount --bind {src} {dst}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

fn unbind(dst: &str) -> Result<(), String> {
    let table = crate::mountinfo().map_err(|e| format!("the mount table: {e}"))?;
    if !mount_points(&table).iter().any(|p| p == dst) {
        return Ok(());
    }
    let ok = |args: &[&str]| {
        Command::new("umount")
            .args(args)
            .status()
            .is_ok_and(|s| s.success())
    };
    if ok(&[dst]) {
        return Ok(());
    }
    // Something still holds a file: a process killed a moment ago lets go
    // within seconds.
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(300));
        if ok(&[dst]) {
            return Ok(());
        }
    }
    // Last resort: detach the bind. It is in no list any more but keeps the
    // disk open until its holder ends; the pool's close ends the photo
    // service's processes first ([`let_go`]).
    if ok(&["--lazy", dst]) {
        eprintln!("ALP-OS Live: {dst} was busy; detached");
        return Ok(());
    }
    Err(format!("{dst} could not be unmounted"))
}

/// What [`settle_database`] needs to know.
struct Before {
    /// The pool is open without one of its disks: read-only, and maybe older
    /// than it really is (its log is not replayed), so nothing is concluded
    /// from what is not there.
    degraded: bool,
    /// Postgres runs already: this start is not the first since the computer
    /// was turned on.
    running: bool,
    /// A gallery waits to be brought back, and whether the backup it was
    /// noted for is on this archive.
    noted: Option<bool>,
    /// alpd has a key of this gallery: its database worked, whatever
    /// [`first_mark`] says (an older version does not know the mark).
    owned: bool,
}

/// There from before Postgres makes the database folder `pg` until that
/// database worked once (ADR 0071). Beside the folder, so it goes where the
/// database goes.
fn first_mark(pg: &Path) -> PathBuf {
    pg.with_extension("first")
}

/// The database answered: from now on no start sets it aside. Synced before
/// it returns; an error means nobody may own the gallery yet.
pub(crate) fn database_works() -> Result<(), Fail> {
    unmark_first(&Path::new(DATA).join("postgres"))
        .map_err(|e| failed(format!("The gallery's first start could not be noted: {e}")))
}

fn unmark_first(pg: &Path) -> Result<(), String> {
    let mark = first_mark(pg);
    match fs::remove_file(&mark) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => crate::pool::sync_parent(&mark),
    }
}

/// The database folder `pg` and the note of a restore, before Postgres can
/// start (ADR 0072); `true`: Postgres will make a new database there. While
/// a restore waits, what a cut-off start or restore left in the folder holds
/// nothing of its own and may not even start: it is removed. A new database
/// on an archive that already holds a gallery (`note` looks): its backup is
/// put back once the photo service runs (ADR 0025).
///
/// A database that never worked since it was made (turned off in its first
/// start) may never start: it is moved aside and a new one is made (ADR
/// 0071). One without [`first_mark`] is never touched.
fn settle_database(
    pg: &Path,
    now: &Before,
    note: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    let io = |e: std::io::Error| format!("{}: {e}", pg.display());
    if now.degraded {
        return Ok(false);
    }
    if now.noted.is_some() && !now.running && pg.exists() {
        eprintln!("ALP-OS Live: gallery: starting again with a new database for the restore");
        fs::remove_dir_all(pg).map_err(io)?;
    }
    // Empty: the computer was turned off before Postgres first started.
    let empty = || match fs::read_dir(pg) {
        Ok(mut d) => Ok(d.next().is_none()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(io(e)),
    };
    let mut new = empty()?;
    if !new && !now.running && !now.owned && first_mark(pg).exists() {
        eprintln!(
            "ALP-OS Live: gallery: its first start was cut off; starting with a new database"
        );
        // One is kept, not one for each cut.
        let aside = pg.with_extension("unfinished");
        match fs::remove_dir_all(&aside) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io(e)),
            _ => fs::rename(pg, &aside).map_err(io)?,
        }
        new = true;
    }
    // Another archive than the one the note was made for: its own newest.
    if now.noted.map_or(new, |here| !here) {
        note()?;
    }
    if new {
        // Never through a link: this folder is the photo service's user's.
        let mark = first_mark(pg);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&mark)
            .and_then(|f| f.sync_all())
        {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(io(e)),
            _ => crate::pool::sync_parent(&mark)?,
        }
    }
    Ok(new)
}

/// Does the photo service's database run already?
fn postgres_running() -> bool {
    fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .any(|p| {
            fs::read_to_string(p.path().join("comm"))
                .is_ok_and(|c| matches!(c.trim(), "postgres" | "initdb"))
        })
}

fn db_password() -> Result<Zeroizing<String>, String> {
    let path = Path::new(SECRETS).join("db-password");
    if let Ok(p) = fs::read_to_string(&path) {
        let p = Zeroizing::new(p.trim().to_string());
        if !p.is_empty() {
            return Ok(p);
        }
    }
    let pw = admin_password().map_err(|e| e.message)?;
    write_secret(&path, &pw).map_err(|e| e.message)?;
    Ok(pw)
}

/// Is this an installed system or a stick that keeps a pool (a seed or a
/// pool record on its state)? `/var` is RAM on both (same kernel command
/// line), so it says nothing; and the installed index is only 1 GiB (CI run
/// 50118748383: "no space left" writing the store into it). The first boot of
/// a Live setup has neither file yet, so its early unpack goes to the index
/// and survives the pool made later; from the next boot a pool is the place.
fn on_live() -> bool {
    !(Path::new(crate::pool::SEED).exists() || Path::new(crate::pool::RECORD).exists())
}

/// Where podman's image store is kept: on Live a folder in the index next
/// to [`DATA`] (a pool's `@immich` is bound over `DATA` later and must not
/// hide it); on an installed system inside `DATA`, which is the pool's
/// `@immich` (the index is only 1 GiB there).
pub fn store_source(live: bool) -> String {
    if live {
        LIVE_STORE.to_string()
    } else {
        format!("{DATA}/store")
    }
}

/// Whether the image store is in its lasting place, so the unpack may
/// start: on ALP-OS Live as soon as the index is open; on an installed
/// system only once the pool's `@immich` is bound at [`DATA`]
/// (`pool::show_immich`). Unpacking before that would fill the 1 GiB index
/// and leave the store under the later bind (combined 0.2.89 CI,
/// T-IMMICH-03 reopen).
pub fn store_ready() -> bool {
    store_ready_with(
        is_mount_point(crate::index::MNT),
        on_live(),
        is_mount_point(DATA),
    )
}

fn store_ready_with(index_open: bool, live: bool, data_bound: bool) -> bool {
    index_open && (live || data_bound)
}

/// The folder the photo service's data lives in must be the place it will
/// keep: with a pool (`pool.toml`), its `@immich` must be bound at [`DATA`]
/// first, or Postgres would write into the index and the bind would hide it
/// later (looks like lost photos).
fn data_place_ready(pool_recorded: bool, data_bound: bool) -> Result<(), String> {
    if pool_recorded && !data_bound {
        return Err(
            "the photo folder on the archive disk is not attached yet; the photo service waits for the archive disk"
                .into(),
        );
    }
    Ok(())
}

/// What the image unpack needs, once the store is in its lasting place
/// (`store_ready`; run by `alp-immich-images.service` as root; ADR 0015
/// addendum 2026-12-14): podman's image store bound at [`STORE`] and the
/// loader's progress file. Not the data folder: that waits for the archive
/// ([`prepare`]). On Live the archive may not exist yet.
pub fn prepare_store() -> Result<(), String> {
    // Asked once: the place that was looked at is the one that is used.
    let live = on_live();
    if !store_ready_with(
        is_mount_point(crate::index::MNT),
        live,
        is_mount_point(DATA),
    ) {
        return Err("the place for the photo service's image store is not open yet".into());
    }
    let src = store_source(live);
    if !live {
        ensure_dir(Path::new(DATA), 0o750, UID, UID, true)?;
    }
    ensure_dir(Path::new(&src), 0o750, UID, UID, true)?;
    ensure_dir(Path::new(STORE), 0o755, 0, 0, false)?;
    bind(&src, STORE)?;
    if !Path::new("/run/alp").exists() {
        fs::create_dir("/run/alp").map_err(|e| format!("/run/alp: {e}"))?;
        let _ = fs::set_permissions("/run/alp", fs::Permissions::from_mode(0o755));
    }
    // The immich user must pass through /run/alp to reach the bind. On the
    // installed system the pool code made /run/alp first, root-only, and
    // the user's units saw no mount point there (T-IMMICH-03, 2026-11-26).
    // Passing through is enough: nothing in it is listed or read.
    let m = fs::metadata("/run/alp")
        .map_err(|e| format!("/run/alp: {e}"))?
        .mode();
    if m & 0o011 != 0o011 {
        let _ = fs::set_permissions("/run/alp", fs::Permissions::from_mode((m & 0o7777) | 0o011));
    }
    ensure_dir(Path::new(RUN), 0o750, 0, UID, true)?;
    // The user's home is a plain folder in RAM until the data is bound
    // there ([`prepare`]); podman needs to write its small settings in it.
    if !is_mount_point(HOME) {
        ensure_dir(Path::new(HOME), 0o755, UID, UID, true)?;
    }
    // The image loader (immich user) may write its progress here (T21);
    // it cannot create files in RUN itself. Made once per boot (RUN is in
    // RAM): `prepare` runs again when the archive opens, maybe while the
    // loader is half way, and must not reset its progress.
    let status = Path::new(LOAD_STATUS);
    if !status.exists() {
        fs::write(status, "state=waiting\n").map_err(|e| format!("{LOAD_STATUS}: {e}"))?;
    }
    // Also one of an earlier call that failed here: the loader must write it.
    if fs::symlink_metadata(status).is_ok_and(|m| m.is_file() && m.uid() != UID) {
        std::os::unix::fs::lchown(status, Some(UID), Some(UID))
            .and_then(|()| fs::set_permissions(status, fs::Permissions::from_mode(0o644)))
            .map_err(|e| format!("{LOAD_STATUS}: {e}"))?;
    }
    Ok(())
}

/// Was this folder made without copy-on-write, so btrfs keeps no checksums
/// of what is in it?
fn no_checksums(dir: &Path) -> bool {
    Command::new("lsattr")
        .arg("-d")
        .arg(dir)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            let text = String::from_utf8_lossy(&o.stdout).into_owned();
            text.split_whitespace().next().map(|f| f.contains('C'))
        })
        .unwrap_or(false)
}

/// A real second copy (never shared blocks), on the disk before it returns.
fn copy_folder(from: &Path, to: &Path) -> Result<(), String> {
    let run = |cmd: &str, args: &[&std::ffi::OsStr]| -> Result<(), String> {
        let o = Command::new(cmd)
            .args(args)
            .output()
            .map_err(|e| format!("{cmd}: {e}"))?;
        if o.status.success() {
            Ok(())
        } else {
            Err(format!(
                "{cmd}: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            ))
        }
    };
    // The service has 180 s to start: a database too big for this keeps the
    // way it was, and the gallery starts.
    run(
        "timeout",
        &[
            "100".as_ref(),
            "cp".as_ref(),
            "-a".as_ref(),
            "--reflink=never".as_ref(),
            "--".as_ref(),
            from.as_os_str(),
            to.as_os_str(),
        ],
    )?;
    run("sync", &["-f".as_ref(), to.as_os_str()])
}

/// An archive that was on one disk, or on two before 0.3, has its database
/// without checksums: after one disk dropped out for a while, nothing could
/// tell its old pages from the new ones. The database is copied into a new
/// folder that has them, before anything uses it. A cut at any point leaves
/// one whole database, and this finds it. A copy that failed is not tried at
/// every start again (`postgres.kept`).
fn checksums_again(
    data: &Path,
    without: &dyn Fn(&Path) -> bool,
    copy: &dyn Fn(&Path, &Path) -> Result<(), String>,
) -> Result<(), String> {
    let (pg, new, old) = (
        data.join("postgres"),
        data.join("postgres.new"),
        data.join("postgres.old"),
    );
    let said = |e: std::io::Error| format!("{}: {e}", pg.display());
    // An empty folder made in its place (by a start that could not put the
    // old one back) is no database: `old` would be thrown away for it.
    if old.exists() && fs::read_dir(&pg).is_ok_and(|mut d| d.next().is_none()) {
        fs::remove_dir(&pg).map_err(said)?;
    }
    let gone = |d: &Path| match fs::remove_dir_all(d) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(said(e)),
        _ => Ok(()),
    };
    if !pg.exists() {
        if !old.exists() {
            return Ok(());
        }
        // Cut between the two names: the first one goes back.
        fs::rename(&old, &pg).map_err(said)?;
    }
    gone(&new)?;
    gone(&old)?;
    let kept = data.join("postgres.kept");
    if kept.exists() || is_link(&pg) || !without(&pg) {
        return Ok(());
    }
    if let Err(e) = copy(&pg, &new) {
        let _ = fs::write(&kept, "");
        gone(&new)?;
        return Err(e);
    }
    let sync = || fs::File::open(data).and_then(|d| d.sync_all());
    fs::rename(&pg, &old).map_err(said)?;
    if let Err(e) = fs::rename(&new, &pg) {
        fs::rename(&old, &pg).map_err(said)?;
        return Err(said(e));
    }
    sync().map_err(said)?;
    gone(&old)
}

/// Everything Immich needs before its pod starts (run by
/// `alp-immich.service` as root): [`prepare_store`], the originals
/// folders on the archive bound at `ORIGINALS_BIND`, the database password
/// file and the device certificate.
pub fn prepare() -> Result<(), String> {
    if !is_mount_point(crate::index::MNT) {
        return Err("the index is not open".into());
    }
    if !is_mount_point(ARCHIVE_FILES) {
        return Err("the archive is not open".into());
    }
    if crate::pool::is_degraded() {
        return Err(READ_ONLY.into());
    }
    prepare_store()?;
    // Nothing of the photo service's data before the pool's `@immich` is
    // the folder: see `data_place_ready`.
    data_place_ready(crate::pool::record().is_some(), is_mount_point(DATA))?;
    // The data folder (index, or the pool's `@immich`) is the user's home.
    ensure_dir(Path::new(DATA), 0o750, UID, UID, true)?;
    ensure_dir(Path::new(HOME), 0o755, 0, 0, false)?;
    bind(DATA, HOME)?;
    // Index: home, database, cache, thumbnails (btrfs, real owners).
    let data = Path::new(DATA);
    let pg = data.join("postgres");
    let running = postgres_running();
    let two_disks = crate::pool::record().is_some_and(|r| r.members.len() > 1);
    // First: a copy that was cut off may have left the database under its
    // other name, and `settle_database` would take that for a missing one.
    // Also with one disk (the second one may have left since), where nothing
    // is copied. Never under a database that runs (`prepare` can run again).
    if !running
        && let Err(e) = checksums_again(data, &|p| two_disks && no_checksums(p), &copy_folder)
    {
        // Its database is under the other name and could not be put back:
        // a start now would make an empty one (K033-01).
        if !pg.exists() && data.join("postgres.old").exists() {
            return Err(e);
        }
        // The database stays as it was and works.
        eprintln!("alp: the gallery's database keeps no checksums yet: {e}");
    }
    ensure_dir(&data.join("valkey"), 0o700, UID, UID, false)?;
    ensure_dir(&data.join("data"), 0o750, UID, UID, true)?;
    for d in ORIGINAL_DIRS {
        // Mount points for the archive's folders inside /data.
        ensure_dir(&data.join("data").join(d), 0o750, UID, UID, false)?;
    }
    // Archive: the originals, never anywhere else.
    let orig = Path::new(ORIGINALS);
    if is_link(Path::new(ARCHIVE_FILES)) {
        return Err(format!("{ARCHIVE_FILES}: is a link, not a folder"));
    }
    ensure_dir(orig, 0o700, UID, UID, true)?;
    for d in ORIGINAL_DIRS {
        ensure_dir(&orig.join(d), 0o700, UID, UID, true)?;
    }
    ensure_dir(Path::new(ORIGINALS_BIND), 0o700, UID, UID, false)?;
    // Checked again right before the mount.
    if is_link(orig) {
        return Err(format!("{ORIGINALS}: is a link, not a folder"));
    }
    bind(ORIGINALS, ORIGINALS_BIND)?;
    // Imported photos: only alpd writes there; the server gets it read-only.
    let imports = Path::new(ARCHIVE_FILES).join(crate::layout::CAMERAS);
    ensure_dir(&imports, 0o700, UID, UID, true)?;
    ensure_dir(Path::new(IMPORTS_BIND), 0o700, UID, UID, false)?;
    if is_link(&imports) {
        return Err(format!("{}: is a link, not a folder", imports.display()));
    }
    bind(&imports.to_string_lossy(), IMPORTS_BIND)?;
    let now = Before {
        degraded: crate::pool::is_degraded(),
        running,
        noted: crate::immich_restore::noted(),
        owned: key_path().exists(),
    };
    let pg_new = settle_database(&pg, &now, || {
        crate::immich_restore::mark_if_backup().map_err(|e| e.message)
    })?;
    ensure_dir(&pg, 0o700, UID, UID, false)?;
    if pg_new && key_path().exists() {
        // Of a database that is gone; it would count as this one's.
        fs::remove_file(key_path())
            .map_err(|e| e.to_string())
            .and_then(|()| crate::pool::sync_parent(&key_path()))?;
    }
    if pg_new && !two_disks {
        // No copy-on-write for the database on btrfs (fewer writes on the
        // stick; Postgres has its own checksums). Best effort.
        // Never on a pool of two disks: files without copy-on-write have no
        // checksums, so after one disk dropped out for a while (a loose USB
        // cable) neither btrfs nor a repair can tell the old database pages
        // from the new ones, and both are read (ADR 0067).
        let _ = Command::new("chattr").arg("+C").arg(&pg).output();
    }
    // The photo service's settings (smart search, ADR 0056): the server
    // reads this copy; alpd rewrites it when smart search is turned on or
    // off. A missing one is the image's own (machine learning off), so the
    // server always finds a file.
    let kept = Path::new(SMART_SEARCH_ON)
        .exists()
        .then(|| fs::read_to_string(SETTINGS_KEPT).ok())
        .flatten();
    ensure_settings(
        Path::new(SETTINGS_SHIPPED),
        Path::new(SETTINGS),
        kept.as_deref(),
    )?;
    // Database password: random once, kept in the index; the file the
    // units read is in RAM, readable only by the immich user.
    let pw = db_password()?;
    let env = Path::new(RUN).join("db.env");
    let tmp = env.with_extension("tmp");
    let io = |e: std::io::Error| format!("{}: {e}", env.display());
    let _ = fs::remove_file(&tmp);
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(io)?;
    f.write_all(db_env(&pw).as_bytes()).map_err(io)?;
    std::os::unix::fs::chown(&tmp, Some(UID), Some(UID)).map_err(io)?;
    fs::rename(&tmp, &env).map_err(io)?;
    // Device certificate for nginx (443) and the certificate page (80).
    let address = crate::live::main_address(&crate::live::ports());
    let mut tls = Command::new(TLS_TOOL);
    if let Some(a) = &address {
        tls.arg(a);
    }
    match tls.output() {
        Ok(o) if o.status.success() => {}
        // Immich still starts; pairing tries again (`certificate_for`).
        Ok(o) => eprintln!(
            "ALP-OS Live: certificate not made: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        ),
        Err(e) => eprintln!("ALP-OS Live: certificate not made: {e}"),
    }
    Ok(())
}

/// The image's settings for the photo service (machine learning off).
pub const SETTINGS_SHIPPED: &str = "/usr/share/alp/immich/immich.json";
/// The copy the server reads (`immich-server.container`), written by
/// [`prepare`] when missing and by alpd's smart search switch.
pub const SETTINGS: &str = "/run/alp/immich/immich.json";

/// The settings with smart search on, kept by alpd in the index, so that
/// the photo service has them at its start. Without it every start ran with
/// the image's settings first and was restarted by alpd half a minute later,
/// under the hands of whoever had opened the gallery (field report 0.3.5:
/// "Importing a module script failed").
pub const SETTINGS_KEPT: &str = "/var/lib/alp-index/alp/ml/photo-settings.json";
/// Smart search is on (`alp_ml::switch::ENABLED_PATH`; a crate this one
/// cannot use).
pub const SMART_SEARCH_ON: &str = "/var/lib/alp-index/alp/ml/enabled";

/// What [`SETTINGS_KEPT`] holds: the settings, and the image's own that they
/// were made from.
pub fn keep_settings(shipped: &str, made: &str) -> String {
    json!({"from": shipped, "settings": made}).to_string()
}

/// The kept settings, when they were made from this image's.
fn kept_settings(kept: &str, shipped: &str) -> Option<String> {
    let v: Value = serde_json::from_str(kept).ok()?;
    (v["from"].as_str() == Some(shipped))
        .then(|| v["settings"].as_str().map(str::to_string))
        .flatten()
}

/// [`SETTINGS`] when it is not there yet: the `kept` ones, else
/// [`SETTINGS_SHIPPED`] (0644: it holds no secret; the server reads it as
/// uid 50000).
fn ensure_settings(shipped: &Path, at: &Path, kept: Option<&str>) -> Result<(), String> {
    if at.is_file() {
        return Ok(());
    }
    let io = |e: std::io::Error| format!("{}: {e}", at.display());
    let own = fs::read_to_string(shipped).map_err(|e| format!("{}: {e}", shipped.display()))?;
    let text = kept.and_then(|k| kept_settings(k, &own)).unwrap_or(own);
    let tmp = at.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&tmp)
        .map_err(io)?;
    f.write_all(text.as_bytes()).map_err(io)?;
    f.sync_all().map_err(io)?;
    fs::rename(&tmp, at).map_err(io)
}

/// A command as the photo service's user, with its user manager and its
/// podman; ended after `secs`.
fn as_the_service(secs: u32) -> Command {
    let uid = UID.to_string();
    let mut c = Command::new("timeout");
    c.arg(secs.to_string())
        .args(["setpriv", "--reuid", &uid, "--regid", &uid])
        .args(["--clear-groups", "--"])
        .args(["env", &format!("XDG_RUNTIME_DIR=/run/user/{uid}")])
        .arg(format!("HOME={HOME}"))
        .current_dir("/");
    c
}

/// Which run of its server is the present one (systemd's `InvocationID=`).
fn server_run() -> Option<String> {
    let o = as_the_service(5)
        .args(["systemctl", "--user", "show", "-p", "InvocationID"])
        .args(["--value", "immich-server.service"])
        .output()
        .ok()?;
    let id = String::from_utf8_lossy(&o.stdout).trim().to_string();
    (o.status.success() && !id.is_empty()).then_some(id)
}

/// The run that [`restart_server`] ends.
static OLD_RUN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Restart the photo service's server (its user manager), so it reads new
/// settings. The database and the cache keep running. `true` when asked.
pub fn restart_server() -> bool {
    let old = server_run();
    let asked = as_the_service(15)
        .args(["systemctl", "--user", "restart", "--no-block"])
        .arg("immich-server.service")
        .status()
        .is_ok_and(|s| s.success());
    if asked {
        *OLD_RUN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = old;
    }
    asked
}

/// The photo service answers, and it is not the run that a restart is just
/// ending: that one still answered, and what it was asked then was lost.
pub fn answers_after_restart() -> bool {
    let mut old = OLD_RUN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if old.is_some() {
        if server_run().is_none_or(|now| Some(&now) == old.as_ref()) {
            return false;
        }
        *old = None;
    }
    ping()
}

/// What the photo service's database holds for smart search, counted. Its API
/// does not tell: a photo whose look failed counts as done there (it notes
/// the error in its log only).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Looked {
    /// Photos and videos in the gallery.
    pub all: u64,
    /// Those that can be searched.
    pub done: u64,
    /// Those that it would look at when asked to.
    pub open: u64,
}

/// "Would look at": as `streamForEncodeClip` chooses them (v3.3.3,
/// asset-job.repository.ts). T-GALLERY-01 runs these very words.
const LOOKED_SQL: &str = r#"SELECT count(*), count(s."assetId"), count(*) FILTER (WHERE s."assetId" IS NULL AND EXISTS (SELECT 1 FROM asset_file f WHERE f."assetId" = a.id AND f.type = 'preview') AND EXISTS (SELECT 1 FROM asset_job_status j WHERE j."assetId" = a.id)) FROM asset a LEFT JOIN smart_search s ON s."assetId" = a.id WHERE a.visibility <> 'hidden' AND a."deletedAt" IS NULL"#;

/// Counts. `None`: the database does not answer.
pub fn looked() -> Option<Looked> {
    let o = as_the_service(30)
        .args(["podman", "exec", "immich-postgres"])
        .args(["psql", "-U", "postgres", "-d", "immich", "-At"])
        .args(["-c", LOOKED_SQL])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    o.status
        .success()
        .then(|| looked_of(&String::from_utf8_lossy(&o.stdout)))?
}

fn looked_of(line: &str) -> Option<Looked> {
    let mut n = line.trim().split('|').map(str::parse);
    match (n.next(), n.next(), n.next(), n.next()) {
        (Some(Ok(all)), Some(Ok(done)), Some(Ok(open)), None) => Some(Looked { all, done, open }),
        _ => None,
    }
}

/// Start the photo service's smart search run (ADR 0056): `all` for every
/// photo (after a model change), else only photos not done yet. With
/// alpd's own key: the family key has no job rights (review H2). Same call
/// as the restore's thumbnail run (`PUT /jobs/<queue>`, job.controller.ts,
/// v3.3.3). `Ok(false)`: a run is going on already, so nothing was started
/// (queue.service.ts answers 400 then).
pub fn start_smart_search(all: bool) -> Result<bool, Fail> {
    let k = kept_admin_key().ok_or_else(|| failed("the gallery is not set up yet"))?;
    let r = call(
        "PUT",
        "/jobs/smartSearch",
        &api_key_header(&k),
        Some(&json!({"command": "start", "force": all})),
    )?;
    if (200..300).contains(&r.status) {
        Ok(true)
    } else if r.status == 400 && String::from_utf8_lossy(&r.body).contains("already running") {
        Ok(false)
    } else {
        Err(failed(format!(
            "the photo service did not start smart search (answer {})",
            r.status
        )))
    }
}

/// The queue of the photo service's smart search.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Waiting {
    /// Photos that wait to be looked at (0: it is not busy).
    pub photos: u64,
    /// Jobs that come before that, and bring it more.
    pub before: u64,
    /// It stands still.
    pub paused: bool,
}

/// `None` when the photo service does not say (not set up, not answering, or
/// an answer of another shape).
pub fn smart_search_waiting() -> Option<Waiting> {
    waiting_of(&queues()?)
}

fn waiting_of(queues: &Value) -> Option<Waiting> {
    let find = |name: &str| queues.as_array()?.iter().find(|q| q["name"] == name);
    let count = |name: &str| {
        let c = &find(name)?["statistics"];
        let n = |k: &str| c[k].as_u64();
        // The waiting jobs of a paused queue are its "paused" ones.
        let later = n("delayed").unwrap_or(0) + n("paused").unwrap_or(0);
        Some(n("active")? + n("waiting")? + later)
    };
    Some(Waiting {
        photos: count("smartSearch")?,
        before: count("metadataExtraction")? + count("thumbnailGeneration")?,
        paused: find("smartSearch")?["isPaused"].as_bool()?,
    })
}

/// Lets the photo service's look at the photos stand still, or go on
/// (`PUT /queues/<name>`, queue.controller.ts, v3.3.3). The photo it is at is
/// finished; searching goes on.
pub fn pause_smart_search(pause: bool) -> Result<(), Fail> {
    let k = kept_admin_key().ok_or_else(|| failed("the gallery is not set up yet"))?;
    let r = call(
        "PUT",
        "/queues/smartSearch",
        &api_key_header(&k),
        Some(&json!({ "isPaused": pause })),
    )?;
    if (200..300).contains(&r.status) {
        Ok(())
    } else {
        Err(failed(format!(
            "the photo service did not change its scan (answer {})",
            r.status
        )))
    }
}

/// After `user@50000.service` stopped: undo the binds, forget the
/// database password file. The home goes too: `alp-immich.service` stops
/// the manager, and the index may be unmounted next (power off, encrypt).
pub fn cleanup() -> Result<(), String> {
    let _ = fs::remove_file(Path::new(RUN).join("db.env"));
    let a = unbind(ORIGINALS_BIND);
    let b = unbind(HOME);
    let c = unbind(IMPORTS_BIND);
    a.and(b).and(c)
}

/// Container ids of the photo service's user (/etc/subuid).
const SUB_IDS: std::ops::RangeInclusive<u32> = 50_001..=54_096;
/// The photo service's user manager.
pub const MANAGER: &str = "user@50000.service";

/// Is this uid the photo service's or one of its containers'?
fn is_ours(uid: u32) -> bool {
    uid == UID || SUB_IDS.contains(&uid)
}

/// Before the pool closes: the photo service lets go of it, whatever state
/// its units are in. Stopping them is not enough: a unit stopped while it is
/// still starting skips its `ExecStop=`, so the user's manager stays; a unit
/// whose start was skipped undoes nothing; and a command alpd runs in the
/// server's container is not part of the manager at all. Each of these kept
/// the photo disks open ("could not be closed", CI 2026-12-22). A bind that is
/// still in use after that is an error with its name, never detached: a
/// detached one keeps the disks open and nothing shows it.
pub fn let_go() -> Result<(), String> {
    let quiet = |cmd: &str, args: &[&str]| {
        let _ = Command::new(cmd).args(args).output();
    };
    // One that stands still cannot end.
    crate::breather::let_go_of_old();
    // Without this systemd starts the manager again.
    quiet("loginctl", &["disable-linger", "immich"]);
    quiet("systemctl", &["stop", MANAGER]);
    let binds = [ORIGINALS_BIND, IMPORTS_BIND, HOME, STORE];
    let mut last = Ok(());
    for _ in 0..5 {
        let left = crate::leftovers::kill(&is_ours);
        if left > 0 {
            eprintln!("alp-live: ended {left} leftover processes of the photo service");
            std::thread::sleep(Duration::from_millis(500));
        }
        // Every one, also after one that is busy: all that are, are named.
        let busy: Vec<String> = binds
            .iter()
            .filter(|at| is_mount_point(at))
            .filter_map(|at| match Command::new("umount").arg(at).output() {
                Ok(o) if o.status.success() => None,
                Ok(o) => Some(String::from_utf8_lossy(&o.stderr).trim().to_string()),
                Err(e) => Some(format!("{at}: {e}")),
            })
            .collect();
        last = if busy.is_empty() {
            Ok(())
        } else {
            Err(format!("umount: {}", busy.join("; ")))
        };
        if last.is_ok() && left == 0 {
            return Ok(());
        }
        if last.is_err() {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    last
}

/// Held while the gallery is told and the note goes, and while it is made:
/// so no telling takes away the note of an import that began meanwhile.
static UNSEEN: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// The gallery is not asked again sooner than this.
const TELL_AGAIN: Duration = Duration::from_secs(300);

fn unseen() -> std::sync::MutexGuard<'static, ()> {
    UNSEEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// On the index while imported files may not be in the gallery yet.
fn unseen_note() -> PathBuf {
    crate::index::path("alp/imports-unseen")
}

/// Made before files are copied, and lasting: after a power cut or a
/// photo service that does not answer, alpd tells it later.
fn leave_note(at: &Path) -> std::io::Result<()> {
    let dir = at.parent().unwrap_or(Path::new("/"));
    fs::create_dir_all(dir)?;
    fs::File::create(at)?.sync_all()?;
    fs::File::open(dir)?.sync_all()
}

pub fn note_imports() {
    let _one = unseen();
    if let Err(e) = leave_note(&unseen_note()) {
        eprintln!("alpd: import: no note for the gallery: {e}");
    }
}

fn tell(at: &Path, show: impl FnOnce() -> Result<(), Fail>) -> Result<(), Fail> {
    show()?;
    let _ = fs::remove_file(at);
    Ok(())
}

/// [`show_imports`] by an import that just ended; the note goes with it.
pub fn show_noted() -> Result<(), Fail> {
    let _one = unseen();
    tell(&unseen_note(), show_imports)
}

/// alpd's tick: tell the gallery of imports it has not heard of.
pub fn imports_tick() {
    static LAST: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
    let at = unseen_note();
    if !crate::index::is_open()
        || !crate::archive::is_open()
        || crate::immich_restore::pending()
        || !at.exists()
    {
        return;
    }
    {
        let mut last = LAST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if last.is_some_and(|t| t.elapsed() < TELL_AGAIN) || !ping() {
            return;
        }
        *last = Some(Instant::now());
    }
    let _one = unseen();
    // An import that is still copying tells the gallery itself.
    if crate::importjob::working() {
        return;
    }
    if let Err(e) = tell(&at, show_imports) {
        eprintln!("alpd: import: the gallery was not told: {}", e.message);
    }
}

/// The id of the library of imports; `None`: there is none yet.
pub fn imports_library_id() -> Result<Option<String>, Fail> {
    let Some(k) = kept_admin_key() else {
        return Ok(None);
    };
    let Some(owner) = family_id(&k)? else {
        return Ok(None);
    };
    let list = call("GET", "/libraries", &api_key_header(&k), None)?;
    let v = list
        .json()
        .filter(|v| list.status == 200 && v.is_array())
        .ok_or_else(|| failed(format!("no library list (answer {})", list.status)))?;
    Ok(imports_library(&v, &owner))
}

/// Show what was imported in the gallery: the family's external library over
/// the imported folders (made once), and a look through it now. It reads
/// new files only.
pub fn show_imports() -> Result<(), Fail> {
    let Some(k) = kept_admin_key() else {
        return Err(failed("the gallery is not set up yet"));
    };
    let auth = api_key_header(&k);
    let owner = family_id(&k)?.ok_or_else(|| failed("the gallery is not set up yet"))?;
    // An error here is not "there is none": a second library over the same
    // folders shows every imported photo twice.
    let id = match imports_library_id()? {
        Some(id) => id,
        None => {
            let r = call(
                "POST",
                "/libraries",
                &auth,
                Some(&json!({"ownerId": owner, "name": IMPORTS_NAME,
                    "importPaths": [IMPORTS_SEEN], "exclusionPatterns": []})),
            )?;
            r.json()
                .filter(|_| r.status == 201)
                .and_then(|v| safe_id(&v["id"]))
                .ok_or_else(|| {
                    failed(format!(
                        "the photo service made no library (answer {})",
                        r.status
                    ))
                })?
        }
    };
    let r = call("POST", &format!("/libraries/{id}/scan"), &auth, None)?;
    if (200..300).contains(&r.status) {
        Ok(())
    } else {
        Err(failed(format!(
            "the photo service did not look for new photos (answer {})",
            r.status
        )))
    }
}

/// The photo service's queues and how much waits in each (`GET /queues`,
/// v3.3.3: `[{name, isPaused, statistics}]`), for the live panel. Numbers
/// only, never which photos. `None`: no answer.
pub fn queues() -> Option<Value> {
    let k = kept_admin_key()?;
    call("GET", "/queues", &api_key_header(&k), None)
        .ok()
        .filter(|r| r.status == 200)?
        .json()
        .filter(Value::is_array)
}

/// Our library of the family's account in Immich's list (pure).
fn imports_library(list: &Value, owner: &str) -> Option<String> {
    list.as_array()?
        .iter()
        .find(|l| {
            l["ownerId"] == owner
                && l["importPaths"]
                    .as_array()
                    .is_some_and(|p| p.iter().any(|x| x == IMPORTS_SEEN))
        })
        .and_then(|l| safe_id(&l["id"]))
}

/// An id as the photo service writes them (36 hex digits and dashes), or `None`.
pub fn safe_id(v: &Value) -> Option<String> {
    v.as_str()
        .filter(|s| s.len() == 36 && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
        .map(str::to_string)
}

/// alpd's admin key as kept in the index; never makes one.
fn kept_admin_key() -> Option<Zeroizing<String>> {
    let k = Zeroizing::new(
        fs::read_to_string(Path::new(SECRETS).join("admin-api-key"))
            .ok()?
            .trim()
            .to_string(),
    );
    (!k.is_empty()).then_some(k)
}

/// After `alp-immich-images.service` stopped the manager: undo the store.
pub fn cleanup_store() -> Result<(), String> {
    unbind(STORE)
}

/// `alpctl live immich prepare | cleanup | prepare-store | cleanup-store`.
pub fn cli(args: &[&str]) -> i32 {
    let r = match args {
        ["prepare"] => prepare(),
        ["cleanup"] => cleanup(),
        // `ExecCondition=` of alp-immich-images.service: exit 1 skips the
        // unit (no failure); the pool's open starts it again.
        ["store-ready"] => {
            if store_ready() {
                Ok(())
            } else {
                println!("the photo service's store is not open yet");
                std::process::exit(1)
            }
        }
        ["prepare-store"] => prepare_store(),
        ["cleanup-store"] => cleanup_store(),
        _ => Err(
            "usage: alpctl live immich prepare | cleanup | prepare-store | cleanup-store".into(),
        ),
    };
    match r {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("ALP-OS Live: Immich: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_empty_bin_list_is_checked_against_the_count() {
        use super::{failed, listed};
        assert!(listed(vec![], || Ok(0)).unwrap().is_empty());
        assert!(listed(vec![], || Ok(2)).is_err());
        assert!(listed(vec![], || Err(failed("no count"))).is_err());
        let one = vec![serde_json::json!({})];
        assert_eq!(listed(one, || panic!("not asked")).unwrap().len(), 1);
    }

    #[test]
    fn the_bin_time_is_asked_after_the_change_and_not_in_the_future() {
        let q = super::binned_query("x", 1_794_644_153, 1_794_700_000);
        assert_eq!(
            q["filter"]["trashedAt"],
            serde_json::json!({"gt": "2026-11-14T08:15:55.000Z", "lte": "2026-11-14T23:46:40.000Z"})
        );
        assert_eq!(q["filter"]["id"]["eq"], "x");
    }

    #[test]
    fn the_note_stays_until_the_gallery_was_told() {
        use super::{failed, fs, leave_note, tell};
        let at = std::env::temp_dir().join(format!("alp-unseen-{}/note", std::process::id()));
        leave_note(&at).unwrap();
        assert!(tell(&at, || Err(failed("starting"))).is_err());
        assert!(at.exists());
        tell(&at, || Ok(())).unwrap();
        assert!(!at.exists());
        let _ = fs::remove_dir_all(at.parent().unwrap());
    }

    #[test]
    fn the_recycle_bin_list() {
        use super::{TRASH_DAYS, day_number, trashed};
        use serde_json::json;
        assert_eq!(day_number("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(day_number("2026-12-24T10:00:00.000Z"), Some(20811));
        assert_eq!(day_number("2024-03-01"), Some(19783));
        assert_eq!(day_number("nonsense"), None);
        let a = json!({"id": "00000000-0000-4000-8000-000000000001", "isTrashed": true,
            "visibility": "timeline", "type": "VIDEO", "originalFileName": "clip.mp4",
            "updatedAt": "2026-12-14T08:00:00.000Z",
            "exifInfo": {"make": "Google", "model": "Pixel 9", "fileSizeInByte": 7}});
        let v = trashed(&a, 20811).unwrap();
        assert_eq!(v["kind"], "video");
        assert_eq!(v["days_left"], TRASH_DAYS - 10);
        assert_eq!(v["size_bytes"], 7);
        let mut kept = a.clone();
        kept["isTrashed"] = json!(false);
        assert!(trashed(&kept, 20811).is_none());
        let mut bad = a.clone();
        bad["id"] = json!("../x");
        assert!(trashed(&bad, 20811).is_none());
        let mut old = a;
        old["updatedAt"] = json!("2020-01-01T00:00:00Z");
        assert_eq!(trashed(&old, 20811).unwrap()["days_left"], 0);
    }

    #[test]
    fn facts_for_the_information_panel() {
        use super::facts_of;
        use serde_json::json;
        let v = json!({"duration": "0:01:35.500000", "exifInfo": {"exifImageWidth": 4032,
            "exifImageHeight": 3024, "orientation": "6", "make": "Google", "model": "Pixel 8",
            "fNumber": 1.7, "exposureTime": "1/320", "iso": 50, "city": "Dor", "state": null,
            "country": "  "}});
        let f = facts_of(&v);
        assert_eq!(
            (f["width"].as_u64(), f["height"].as_u64()),
            (Some(3024), Some(4032))
        );
        assert_eq!(f["seconds"].as_f64(), Some(95.5));
        assert_eq!(f["camera"], "Google Pixel 8");
        assert_eq!(
            (f["iso"].as_u64(), f["exposure"].as_str()),
            (Some(50), Some("1/320"))
        );
        assert!(f["country"].is_null() && f["state"].is_null());
        let photo = facts_of(&json!({"duration": "0:00:00.00000", "exifInfo": null}));
        assert!(photo["seconds"].is_null() && photo["width"].is_null());
    }

    /// The ALP-OS Password never reaches the photo service (audit 0.2.89,
    /// H4): the family account is set with no password argument, and what
    /// phones are given is made by `easy_password`.
    #[test]
    fn a_unit_skipped_before_the_archive_opened_is_started_again() {
        let skipped =
            "ActiveState=inactive\nConditionResult=no\nConditionTimestampMonotonic=1234\n";
        assert!(!super::start_needed(skipped, false));
        assert!(super::start_needed(skipped, true));
        assert!(!super::start_needed("ActiveState=active\n", true));
    }

    /// `(new database, note written)`; `folder`: `None` missing, `Some(false)`
    /// empty, `Some(true)` with a database. Then whether that is still there.
    fn settle(folder: Option<bool>, now: super::Before) -> (bool, bool, bool) {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let pg = std::env::temp_dir().join(format!("alp-pg-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&pg);
        if let Some(full) = folder {
            std::fs::create_dir(&pg).unwrap();
            if full {
                std::fs::write(pg.join("PG_VERSION"), "14").unwrap();
            }
        }
        let mut noted = false;
        let new = super::settle_database(&pg, &now, || {
            noted = true;
            Ok(())
        })
        .unwrap();
        let kept = pg.join("PG_VERSION").exists();
        let _ = std::fs::remove_dir_all(&pg);
        (new, noted, kept)
    }

    #[test]
    fn a_restore_is_noted_before_postgres_first_starts() {
        let now = |noted| super::Before {
            degraded: false,
            running: false,
            noted,
            owned: false,
        };
        assert_eq!(settle(None, now(None)), (true, true, false));
        // Turned off after the folder was made, before Postgres started.
        assert_eq!(settle(Some(false), now(None)), (true, true, false));
        // A database is never touched, unless a restore still waits.
        assert_eq!(settle(Some(true), now(None)), (false, false, true));
        // Then it is made new; the note (and the person's answer) stays.
        assert_eq!(settle(Some(true), now(Some(true))), (true, false, false));
        assert_eq!(settle(None, now(Some(true))), (true, false, false));
        // Not noted: the photo service must not start.
        let gone = std::env::temp_dir().join("alp-pg-never-there");
        assert!(super::settle_database(&gone, &now(None), || Err("full".into())).is_err());
    }

    /// Audit P5: the power went while Postgres made its first database, and
    /// the photo service never started again.
    #[test]
    fn a_database_that_never_worked_is_moved_aside_and_no_other() {
        let now = |running, owned| super::Before {
            degraded: false,
            running,
            noted: None,
            owned,
        };
        let d = std::env::temp_dir().join(format!("alp-pg-first-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir(&d).unwrap();
        let (pg, aside) = (d.join("postgres"), d.join("postgres.unfinished"));
        let start = |now| super::settle_database(&pg, &now, || Ok(())).unwrap();
        // What Postgres leaves in the folder.
        let write = |what: &str| {
            std::fs::create_dir_all(&pg).unwrap();
            std::fs::write(pg.join("PG_VERSION"), what).unwrap();
        };
        let has = |dir: &std::path::Path| std::fs::read_to_string(dir.join("PG_VERSION")).ok();

        // Made before there was a mark: never touched.
        write("old");
        assert!(!start(now(false, false)));
        assert_eq!(has(&pg).as_deref(), Some("old"));
        std::fs::remove_dir_all(&pg).unwrap();

        // Cut off in its first start, twice: a new one each time.
        assert!(start(now(false, false)));
        for half in ["half 1", "half 2"] {
            write(half);
            // Not under a Postgres that runs.
            assert!(!start(now(true, false)));
            assert_eq!(has(&pg).as_deref(), Some(half));
            assert!(start(now(false, false)));
            assert_eq!((has(&pg), has(&aside).as_deref()), (None, Some(half)));
        }

        // It has an owner (set up by a version without the mark): kept.
        write("mine");
        assert!(!start(now(false, true)));
        // It answered once: kept for good.
        super::unmark_first(&pg).unwrap();
        super::unmark_first(&pg).unwrap();
        assert!(!start(now(false, false)));
        assert_eq!(has(&pg).as_deref(), Some("mine"));

        // The mark cannot be made: Postgres must not start.
        std::fs::remove_dir_all(&d).unwrap();
        assert!(super::settle_database(&pg, &now(false, false), || Ok(())).is_err());
    }

    #[test]
    fn a_running_database_or_one_on_a_mirror_without_a_disk_is_left_alone() {
        let now = |degraded, noted| super::Before {
            degraded,
            running: !degraded,
            noted,
            owned: false,
        };
        assert_eq!(
            settle(Some(true), now(false, Some(true))),
            (false, false, true)
        );
        for folder in [None, Some(false), Some(true)] {
            for noted in [None, Some(true), Some(false)] {
                let kept = folder == Some(true);
                assert_eq!(settle(folder, now(true, noted)), (false, false, kept));
            }
        }
    }

    /// Real processes: `prepare` runs again while the database is in use.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_running_postgres_is_seen() {
        let exe = std::env::temp_dir()
            .join(format!("alp-pg-comm-{}", std::process::id()))
            .join("postgres");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        let _ = std::fs::remove_file(&exe);
        // The process is named after the link.
        std::os::unix::fs::symlink("/bin/sleep", &exe).unwrap();
        let mut p = std::process::Command::new(&exe).arg("60").spawn().unwrap();
        // The kernel gives the new name a moment after `spawn` returns.
        let seen = (0..50).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            super::postgres_running()
        });
        let _ = p.kill();
        let _ = p.wait();
        let _ = std::fs::remove_dir_all(exe.parent().unwrap());
        assert!(seen);
    }

    #[test]
    fn a_note_made_for_another_archive_is_made_anew() {
        let now = super::Before {
            degraded: false,
            running: false,
            noted: Some(false),
            owned: false,
        };
        assert_eq!(settle(Some(true), now), (true, true, false));
    }

    #[test]
    fn the_family_account_takes_no_password_argument() {
        let f: fn() -> Result<(), super::Fail> = super::set_family_password;
        let _ = f;
        let r = super::random_bytes::<12>().unwrap();
        let p = crate::index::easy_password(r.as_ref());
        assert_eq!(p.len(), 12);
        assert!(
            p.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        );
    }

    /// The older markers mean "has the ALP-OS Password" or "has the one
    /// password of all phones": they must not count, so that an old index
    /// gives the family account a password nobody knows.
    #[test]
    fn the_old_marker_does_not_count() {
        for old in super::OLD_FAMILY_FILES
            .into_iter()
            .chain(["family-uses-main-password"])
        {
            for new in [super::family_marker(), super::family_password_file()] {
                assert_ne!(new.file_name(), Some(std::ffi::OsStr::new(old)));
            }
        }
    }
    #[test]
    fn a_refused_key_says_why_without_control_characters() {
        let v = serde_json::json!({"message": "Bad\nrequest", "statusCode": 400});
        assert_eq!(
            super::key_refused(400, Some(&v)),
            "The photo service did not give ALPArchive a key (answer 400: Badrequest)."
        );
        assert!(super::key_refused(500, None).contains("answer 500: )"));
    }

    #[test]
    fn the_family_key_cannot_make_other_credentials_or_links() {
        // Review H2: a script in the gallery page holds this key's rights.
        for bad in [
            "apiKey",
            "session.create",
            "session.read",
            "session.update",
            "session.lock",
            "sharedLink",
            "partner",
            "pinCode",
            "auth",
            "adminUser",
            "adminConfig",
            "adminSession",
            "job",
            "queue",
            "library",
            "backup",
            "systemConfig",
            "systemMetadata",
            "serverLicense",
            "userLicense",
            "workflow",
            "duplicate.delete",
            "plugin",
            "albumUser",
            "user.update",
        ] {
            assert!(
                !super::FAMILY_PERMISSIONS.iter().any(|p| p.starts_with(bad)),
                "the family key must not hold {bad}"
            );
        }
        // alpd's own calls as the family: delete, trash, sign a phone out.
        for need in [
            "asset.read",
            "asset.delete",
            "session.delete",
            "asset.upload",
        ] {
            assert!(super::FAMILY_PERMISSIONS.contains(&need), "{need}");
        }
        let mut sorted = super::FAMILY_PERMISSIONS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(
            sorted.len(),
            super::FAMILY_PERMISSIONS.len(),
            "no duplicates"
        );
    }

    /// Every right of the family key is one the pinned photo service knows:
    /// one unknown name makes it refuse the whole key, and phones never get
    /// their password (CI 2026-12-12 to 12-15, `asset.create`). The list is
    /// Immich's own (`immich-permissions.txt`); the version it was taken
    /// from must be the one in images.lock, so a bump makes this fail until
    /// the list is fetched again.
    #[test]
    fn the_family_key_rights_exist_in_the_pinned_immich() {
        let list = include_str!("immich-permissions.txt");
        let known: Vec<&str> = list
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect();
        assert!(known.len() > 100, "the list was read");
        for p in super::FAMILY_PERMISSIONS {
            assert!(
                known.contains(p),
                "the photo service does not know the right {p}"
            );
        }
        assert!(!known.contains(&"asset.create"));
        let from = list
            .lines()
            .find_map(|l| l.strip_prefix("# Immich "))
            .and_then(|l| l.split_whitespace().next())
            .expect("the list names its Immich version");
        let lock = include_str!("../../../image/immich/images.lock");
        let pinned = lock
            .lines()
            .find(|l| l.starts_with("immich-server "))
            .and_then(|l| l.split_whitespace().nth(2))
            .expect("images.lock pins immich-server");
        assert_eq!(
            from, pinned,
            "fetch immich-permissions.txt again for the new Immich"
        );
    }

    #[test]
    fn a_link_in_place_of_a_folder_is_refused() {
        use super::ensure_dir;
        use std::fs;
        use std::os::unix::fs::MetadataExt;
        let dir = std::env::temp_dir().join(format!("alp-immich-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("target")).unwrap();
        let me = fs::metadata(&dir).unwrap();
        std::os::unix::fs::symlink(dir.join("target"), dir.join("link")).unwrap();
        std::os::unix::fs::symlink(dir.join("nowhere"), dir.join("dangling")).unwrap();
        for name in ["link", "dangling"] {
            let r = ensure_dir(&dir.join(name), 0o700, me.uid(), me.gid(), true);
            assert!(r.is_err_and(|e| e.contains("is a link")), "{name}");
        }
        assert!(!dir.join("nowhere").exists());
        assert!(ensure_dir(&dir.join("real"), 0o700, me.uid(), me.gid(), true).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    /// A photo service that answered a moment ago and is busy with a video
    /// backup stays ready; one that never answered, or is silent for
    /// longer than the grace, does not.
    #[test]
    fn a_busy_service_stays_ready_for_a_while() {
        use std::time::{Duration, Instant};
        let grace = Duration::from_secs(600);
        let t0 = Instant::now();
        let mut last = None;
        assert!(!super::ready_now(false, &mut last, t0, grace));
        assert!(super::ready_now(true, &mut last, t0, grace));
        assert!(super::ready_now(
            false,
            &mut last,
            t0 + Duration::from_secs(599),
            grace
        ));
        assert!(!super::ready_now(
            false,
            &mut last,
            t0 + Duration::from_secs(600),
            grace
        ));
        assert!(super::ready_now(
            true,
            &mut last,
            t0 + Duration::from_secs(700),
            grace
        ));
        assert!(super::ready_now(
            false,
            &mut last,
            t0 + Duration::from_secs(900),
            grace
        ));
    }

    #[test]
    fn only_a_plain_key_goes_into_a_header() {
        assert!(super::header_safe("AbC-12_3+/="));
        for bad in ["", "a b", "a\r\nx-api-key: z", "a;b", &"k".repeat(129)] {
            assert!(!super::header_safe(bad), "{bad:?}");
        }
    }

    #[test]
    fn sessions_idle_for_60_days_are_found() {
        assert_eq!(super::unix_of_iso("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(
            super::unix_of_iso("2026-11-14T08:15:55.000Z"),
            Some(1_794_644_155)
        );
        assert_eq!(
            super::unix_of_iso("2024-02-29T12:00:00Z"),
            Some(1_709_208_000)
        );
        for bad in [
            "",
            "yesterday",
            "2026-11-14 08:15:55",
            "2026-13-01T00:00:00Z",
            "2026-11-14T08:15:55+02:00",
            "2026-02-31T00:00:00Z",
            "2026-11-14T08:15:55 Sat Z",
        ] {
            assert_eq!(super::unix_of_iso(bad), None, "{bad}");
        }
        let now = 1_794_644_155;
        let day = 86_400;
        let iso = |secs_ago: u64| {
            // Built from the same function's inverse by search: whole days only.
            let t = now - secs_ago;
            let (d, r) = (t / day, t % day);
            let (mut y, mut left) = (1970, d);
            loop {
                let len = if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) {
                    366
                } else {
                    365
                };
                if left < len {
                    break;
                }
                left -= len;
                y += 1;
            }
            let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
            let months = [
                31,
                if leap { 29 } else { 28 },
                31,
                30,
                31,
                30,
                31,
                31,
                30,
                31,
                30,
                31,
            ];
            let mut m = 0;
            while left >= months[m] {
                left -= months[m];
                m += 1;
            }
            format!(
                "{y:04}-{:02}-{:02}T{:02}:{:02}:{:02}.000Z",
                m + 1,
                left + 1,
                r / 3600,
                r % 3600 / 60,
                r % 60
            )
        };
        assert_eq!(super::unix_of_iso(&iso(61 * day)), Some(now - 61 * day));
        let s = serde_json::json!([
            {"id": "old", "updatedAt": iso(61 * day)},
            {"id": "edge", "updatedAt": iso(60 * day)},
            {"id": "new", "updatedAt": iso(3600)},
            {"id": "future", "updatedAt": "2099-01-01T00:00:00.000Z"},
            {"id": "odd", "updatedAt": "soon"},
            {"updatedAt": iso(90 * day)},
        ]);
        assert_eq!(
            super::idle_sessions(&s, now, super::IDLE_SESSION_SECS),
            vec!["old".to_string()]
        );
        // A clock that is behind (a session "from the future") removes nothing.
        assert!(super::idle_sessions(&s, 0, super::IDLE_SESSION_SECS).is_empty());
    }

    #[test]
    fn devices_leave_out_the_console() {
        let s = serde_json::json!([
            {"id": "a1", "deviceType": "Chrome", "deviceOS": "Linux", "appVersion": null, "updatedAt": "2026-10-28T10:00:00.000Z"},
            {"id": "b2", "deviceType": "Pixel 8", "deviceOS": "Android", "appVersion": "3.3.3", "updatedAt": "2026-10-28T09:00:00.000Z"},
            {"id": "c3", "deviceType": "iPad", "deviceOS": "iOS", "appVersion": "3.3.3", "updatedAt": "2026-10-28T11:00:00.000Z"},
            {"id": "d4", "deviceType": "Safari", "deviceOS": "iOS", "appVersion": "", "updatedAt": "2026-10-27T11:00:00.000Z"}
        ]);
        let d = super::devices(&s);
        let ids: Vec<&str> = d.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids, ["c3", "b2", "d4"]);
        assert_eq!(
            d.iter().map(|x| x.kind).collect::<Vec<_>>(),
            ["tablet", "phone", "browser"]
        );
        assert_eq!(d[1].name, "Pixel 8");
        assert!(d.iter().all(|x| x.pairing.is_none()));
        assert!(super::devices(&serde_json::json!(null)).is_empty());
    }

    #[test]
    fn a_paired_phone_s_sign_in_carries_its_serial() {
        let s = serde_json::json!([
            {"id": "a1", "deviceType": "Pixel 8 #alp-1A2B3C4D", "deviceOS": "Android", "appVersion": "3.3.3", "updatedAt": "2026-10-28T10:00:00.000Z"},
            {"id": "b2", "deviceType": "Pixel 8", "deviceOS": "Android", "appVersion": "3.3.3", "updatedAt": "2026-10-28T09:00:00.000Z"},
            {"id": "c3", "deviceType": "odd #alp-xyz", "deviceOS": "Android", "appVersion": "3.3.3", "updatedAt": "2026-10-28T08:00:00.000Z"},
            {"id": "d4", "deviceType": " #alp-0A", "deviceOS": "Android", "appVersion": "3.3.3", "updatedAt": "2026-10-28T07:00:00.000Z"}
        ]);
        let d = super::devices(&s);
        assert_eq!(
            (d[0].name.as_str(), d[0].pairing.as_deref()),
            ("Pixel 8", Some("1A2B3C4D"))
        );
        assert_eq!(
            (d[1].name.as_str(), d[1].pairing.as_deref()),
            ("Pixel 8", None)
        );
        // Not a serial: kept as it is, not paired.
        assert_eq!(
            (d[2].name.as_str(), d[2].pairing.as_deref()),
            ("odd #alp-xyz", None)
        );
        // No model sent: an empty name, still paired.
        assert_eq!(
            (d[3].name.as_str(), d[3].pairing.as_deref()),
            ("", Some("0A"))
        );
    }

    #[test]
    fn clients_from_ss_lines() {
        let t = "0      0      192.168.1.196:443   192.168.1.50:51234\n\
                 0      0      192.168.1.196:443   192.168.1.50:51240\n\
                 0      0      [::ffff:192.168.1.196]:443 [::ffff:192.168.1.7]:40000\n\
                 0      0      127.0.0.1:443       127.0.0.1:5555\n";
        assert_eq!(super::clients_from_ss(t), ["192.168.1.50", "192.168.1.7"]);
    }

    #[test]
    fn admin_passwords_are_long() {
        assert_eq!(super::admin_password().unwrap().len(), 48);
    }

    #[test]
    fn load_progress_is_told_plainly() {
        use super::{load_message, parse_load};
        let l = parse_load(
            "state=loading\npart=2\nparts=3\nbytes_done=1100000000\nbytes_total=2500000000\n",
        )
        .unwrap();
        assert_eq!(
            load_message(&l).unwrap(),
            "Unpacking the photo service: 44% done (once after setup or an update)…"
        );
        let l = parse_load("state=loading\npart=1\nparts=3\n").unwrap();
        assert_eq!(
            load_message(&l).unwrap(),
            "Unpacking the photo service (once after setup or an update)…"
        );
        assert_eq!(load_message(&parse_load("state=done\n").unwrap()), None);
        assert!(parse_load("").is_none());
        assert!(parse_load("garbage").is_none());
    }

    #[test]
    fn skipped_unit_is_seen() {
        use super::condition_failed;
        assert!(condition_failed(
            "ActiveState=inactive\nConditionResult=no\nConditionTimestampMonotonic=123\n"
        ));
        // Never started: no condition checked yet.
        assert!(!condition_failed(
            "ActiveState=inactive\nConditionResult=no\nConditionTimestampMonotonic=0\n"
        ));
        assert!(!condition_failed(
            "ActiveState=active\nConditionResult=yes\nConditionTimestampMonotonic=5\n"
        ));
    }

    #[test]
    fn mountinfo_points() {
        let m = "36 35 98:0 / /var/lib/alp-index rw,noatime - btrfs /dev/mapper/alp-index rw\n\
                 40 36 0:55 / /var/lib/alp-pool/files rw - fuse.gocryptfs /run/alp/host rw\n\
                 41 36 0:56 / /mnt/My\\040Disk rw - exfat /dev/sdb1 rw\n";
        let p = super::mount_points(m);
        assert_eq!(
            p,
            [
                "/var/lib/alp-index",
                "/var/lib/alp-pool/files",
                "/mnt/My Disk"
            ]
        );
        assert_eq!(super::unescape_mount("a\\134b\\0"), "a\\b\\0");
    }

    #[test]
    fn with_a_clock_that_may_be_wrong_the_trash_is_kept() {
        use super::{SETTINGS_SHIPPED, TRASH_DAYS, TRASH_WAITS, keep_trash, same_settings};
        use std::os::unix::fs::MetadataExt;
        let shipped = include_str!("../../../image/extra/usr/share/alp/immich/immich.json");
        let days = |t: &str| {
            let v: serde_json::Value = serde_json::from_str(t).unwrap();
            (v["trash"]["days"].as_i64(), v["nightlyTasks"].clone())
        };
        let usual = days(shipped);
        assert_eq!(usual.0, Some(TRASH_DAYS), "{SETTINGS_SHIPPED}");
        let at = std::env::temp_dir().join(format!("alp-trash-{}.json", std::process::id()));
        std::fs::write(&at, shipped).unwrap();
        let file = || {
            (
                std::fs::read_to_string(&at).unwrap(),
                at.metadata().unwrap().ino(),
            )
        };
        let first = file();
        keep_trash(&at, TRASH_WAITS).unwrap();
        let waits = file();
        assert_eq!(days(&waits.0), (Some(TRASH_WAITS), usual.1.clone()));
        assert_eq!(
            waits.1, first.1,
            "another file: the container keeps the old one"
        );
        assert!(same_settings(&waits.0, shipped), "this asks for a restart");
        assert!(!same_settings(&waits.0, &shipped.replace("false", "true")));
        keep_trash(&at, TRASH_DAYS).unwrap();
        assert_eq!(file(), first);
        std::fs::write(&at, "{}").unwrap();
        assert!(keep_trash(&at, TRASH_WAITS).is_err());
        std::fs::remove_file(&at).unwrap();
        assert!(keep_trash(&at, TRASH_WAITS).is_ok());
    }

    #[test]
    fn settings_are_copied_once_and_kept() {
        use serde_json::json;
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("alp-immich-settings-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let (shipped, at) = (d.join("shipped.json"), d.join("immich.json"));
        fs::write(&shipped, "{\"a\": 1}").unwrap();
        super::ensure_settings(&shipped, &at, None).unwrap();
        assert_eq!(fs::read_to_string(&at).unwrap(), "{\"a\": 1}");
        assert_eq!(
            fs::metadata(&at).unwrap().permissions().mode() & 0o777,
            0o644
        );
        // alpd's own copy (smart search on) is never replaced.
        fs::write(&at, "{\"ml\": true}").unwrap();
        super::ensure_settings(&shipped, &at, None).unwrap();
        assert_eq!(fs::read_to_string(&at).unwrap(), "{\"ml\": true}");
        // After a restart of the computer: with smart search from the start,
        // unless the image brought other settings.
        fs::remove_file(&at).unwrap();
        let kept = super::keep_settings("{\"a\": 1}", "{\"a\": 1, \"ml\": true}");
        super::ensure_settings(&shipped, &at, Some(&kept)).unwrap();
        assert_eq!(fs::read_to_string(&at).unwrap(), "{\"a\": 1, \"ml\": true}");
        for old in [super::keep_settings("{\"a\": 0}", "{}"), "broken".into()] {
            fs::remove_file(&at).unwrap();
            super::ensure_settings(&shipped, &at, Some(&old)).unwrap();
            assert_eq!(fs::read_to_string(&at).unwrap(), "{\"a\": 1}");
        }
        let _ = fs::remove_dir_all(&d);
        let q = |name: &str, waiting: u64, paused: u64| {
            json!({"name": name, "isPaused": paused > 0, "statistics": {"active": 1,
                "waiting": waiting, "paused": paused, "delayed": 0, "failed": 9, "completed": 9}})
        };
        let w =
            |v: &serde_json::Value| super::waiting_of(v).map(|w| (w.photos, w.before, w.paused));
        let mut all = json!([
            q("thumbnailGeneration", 1, 0),
            q("metadataExtraction", 0, 0),
            q("smartSearch", 3, 0)
        ]);
        assert_eq!(w(&all), Some((4, 3, false)));
        all[2] = q("smartSearch", 0, 7);
        assert_eq!(w(&all), Some((8, 3, true)));
        assert_eq!(w(&json!([q("smartSearch", 3, 0)])), None);
        assert_eq!(w(&json!({})), None);
        assert_eq!(
            super::looked_of("12640|4812|7825\n"),
            Some(super::Looked {
                all: 12640,
                done: 4812,
                open: 7825
            })
        );
        for bad in ["", "1|2", "1|2|x", "1|2|3|4", "ERROR"] {
            assert_eq!(super::looked_of(bad), None, "{bad}");
        }
    }

    #[test]
    fn db_env_has_both_names() {
        assert_eq!(
            super::db_env("ab12"),
            "DB_PASSWORD=ab12\nPOSTGRES_PASSWORD=ab12\n"
        );
    }

    #[test]
    fn fingerprints() {
        let hex = vec!["ab"; 32].join(":");
        let want = hex.to_ascii_uppercase();
        assert_eq!(super::fingerprint(&hex).as_deref(), Some(want.as_str()));
        let line = format!("sha256 Fingerprint={want}\n");
        assert_eq!(super::fingerprint(&line).as_deref(), Some(want.as_str()));
        assert_eq!(super::fingerprint("AB:CD"), None);
        assert_eq!(super::fingerprint(""), None);
        assert_eq!(super::fingerprint(&vec!["zz"; 32].join(":")), None);
    }

    #[test]
    fn the_photo_services_ids_are_those_of_the_image() {
        use super::{MANAGER, SUB_IDS, UID, is_ours};
        assert_eq!(MANAGER, format!("user@{UID}.service"));
        let (start, count) = (SUB_IDS.start(), SUB_IDS.end() - SUB_IDS.start() + 1);
        for f in [
            include_str!("../../../image/extra/etc/subuid"),
            include_str!("../../../image/extra/etc/subgid"),
        ] {
            assert!(f.lines().any(|l| l == format!("immich:{start}:{count}")));
        }
        assert!(is_ours(50_000) && is_ours(50_001) && is_ours(54_096));
        // Root, the Terminal's user and the image's other users never.
        for other in [0, 1000, 49_999, 54_097, 58_415, 200_000] {
            assert!(!is_ours(other), "{other}");
        }
    }

    /// The first start's setup server answers on the socket only: a check
    /// without a host calls the database ready while nothing can connect.
    #[test]
    fn the_database_counts_as_ready_only_over_tcp() {
        let unit = include_str!(
            "../../../image/extra/etc/containers/systemd/users/50000/immich-postgres.container"
        );
        let checks: Vec<&str> = unit.lines().filter(|l| l.contains("pg_isready")).collect();
        assert_eq!(checks.len(), 2);
        for c in checks {
            assert!(c.contains(" --host=127.0.0.1 "), "{c}");
        }
    }

    #[test]
    fn a_logged_path_holds_no_id() {
        assert_eq!(
            super::without_ids("/admin/users/0a1b-22/sessions?name=x"),
            "/admin/users/…/sessions"
        );
        assert_eq!(super::without_ids("/api-keys"), "/api-keys");
    }

    /// systemd.service(5): a oneshot unit stopped while it is still starting
    /// skips `ExecStop=`; only `ExecStopPost=` runs. The user's manager must
    /// go in both cases, before the store is unbound.
    #[test]
    fn a_stop_in_the_middle_of_the_start_ends_the_manager_too() {
        let unit = include_str!("../../../image/units/alp-immich-images.service");
        let post: Vec<&str> = unit
            .lines()
            .filter_map(|l| l.strip_prefix("ExecStopPost="))
            .collect();
        assert_eq!(
            post,
            [
                "-/usr/bin/loginctl disable-linger immich",
                "-/usr/bin/systemctl stop user@50000.service",
                "/usr/bin/alpctl live immich cleanup-store",
            ]
        );
    }

    #[test]
    fn a_link_never_gets_an_owner_or_a_mode() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let d = std::env::temp_dir().join(format!("alp-ensure-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("real")).unwrap();
        std::fs::set_permissions(d.join("real"), std::fs::Permissions::from_mode(0o755)).unwrap();
        symlink(d.join("real"), d.join("link")).unwrap();
        let mode = |p: &str| std::fs::metadata(d.join(p)).unwrap().permissions().mode() & 0o7777;
        let (uid, gid) = {
            use std::os::unix::fs::MetadataExt;
            let m = std::fs::metadata(&d).unwrap();
            (m.uid(), m.gid())
        };
        assert!(super::ensure_dir(&d.join("link"), 0o700, uid, gid, true).is_err());
        assert_eq!(mode("real"), 0o755);
        super::ensure_dir(&d.join("real"), 0o700, uid, gid, true).unwrap();
        assert_eq!(mode("real"), 0o700);
        // New folders, also in a folder that is missing.
        super::ensure_dir(&d.join("a/b"), 0o750, uid, gid, false).unwrap();
        assert_eq!(mode("a/b"), 0o750);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn paths_follow_storage_v2() {
        assert_eq!(super::ORIGINALS, "/var/lib/alp-pool/files/immich");
        assert!(super::ORIGINALS.starts_with(super::ARCHIVE_FILES));
        assert!(super::ORIGINALS_BIND.starts_with(super::RUN));
        assert!(super::DATA.starts_with(crate::index::MNT));
        assert!(super::TLS_DIR.starts_with(crate::index::MNT));
    }

    #[test]
    fn the_imports_library_is_ours_and_the_familys() {
        use super::imports_library;
        let id = "0f8fad5b-d9cb-469f-a165-70867728950e";
        let l = |owner: &str, path: &str, id: &str| serde_json::json!([{"id": id, "ownerId": owner, "importPaths": [path]}]);
        let seen = super::IMPORTS_SEEN;
        assert_eq!(
            imports_library(&l("fam", seen, id), "fam").as_deref(),
            Some(id)
        );
        assert_eq!(imports_library(&l("other", seen, id), "fam"), None);
        assert_eq!(imports_library(&l("fam", "/other", id), "fam"), None);
        assert_eq!(imports_library(&l("fam", seen, "../../users"), "fam"), None);
        assert_eq!(imports_library(&serde_json::json!({}), "fam"), None);
    }

    #[test]
    fn store_waits_for_the_pool_on_an_installed_system() {
        use super::store_ready_with;
        // Live: the index alone is the place; installed: the pool's bind.
        assert!(store_ready_with(true, true, false));
        assert!(!store_ready_with(true, false, false));
        assert!(store_ready_with(true, false, true));
        assert!(!store_ready_with(false, true, true));
        assert!(!store_ready_with(false, false, true));
    }

    #[test]
    fn the_store_stays_out_of_the_folder_a_pool_is_bound_over() {
        use super::{DATA, LIVE_STORE, store_source};
        assert!(!LIVE_STORE.starts_with(&format!("{DATA}/")));
        assert_eq!(store_source(true), LIVE_STORE);
        assert!(store_source(false).starts_with(&format!("{DATA}/")));
    }

    #[test]
    fn the_data_waits_for_a_pools_immich_bind() {
        use super::data_place_ready;
        assert!(data_place_ready(true, false).is_err());
        assert!(data_place_ready(true, true).is_ok());
        assert!(data_place_ready(false, false).is_ok());
    }

    #[test]
    fn unpack_percent_and_busy() {
        use super::{Load, load_busy, load_percent};
        let l = |state: &str, done: u64, total: u64| Load {
            state: state.into(),
            bytes_done: done,
            bytes_total: total,
            ..Load::default()
        };
        // Unknown size: no figure rather than a wrong one.
        assert_eq!(load_percent(&l("loading", 5, 0)), None);
        assert_eq!(load_percent(&l("loading", 0, 800)), Some(0));
        assert_eq!(load_percent(&l("loading", 400, 800)), Some(50));
        // All bytes counted, last layer still being written: not 100 yet.
        assert_eq!(load_percent(&l("loading", 800, 800)), Some(99));
        // A count past the total (store already held a shared layer).
        assert_eq!(load_percent(&l("loading", 900, 800)), Some(99));
        // No overflow with sizes near u64::MAX.
        assert_eq!(
            load_percent(&l("loading", u64::MAX / 2, u64::MAX)),
            Some(49)
        );
        // Busy = the start moves: the 10-minute "stuck" clock waits.
        assert!(load_busy(&l("loading", 0, 0)));
        assert!(load_busy(&l("checking", 0, 0)));
        for s in ["waiting", "done", "failed", ""] {
            assert!(!load_busy(&l(s, 0, 0)), "{s}");
        }
    }

    #[test]
    fn immich_load_and_detail_edges() {
        use super::{LOAD_STATUS, Load, detail, load_message, parse_load};
        use std::path::Path;

        // Helper for parse_load tests
        let parse_test = |text: &str, expected: Option<Load>| {
            let got = parse_load(text);
            assert_eq!(
                got.is_some(),
                expected.is_some(),
                "parse_load('{}') presence mismatch",
                text
            );
            if let (Some(g), Some(e)) = (got, expected) {
                assert_eq!(g, e, "parse_load('{}') mismatch", text);
            }
        };

        // parse_load edge cases
        parse_test("", None);
        parse_test("garbage", None);
        parse_test("part=2\nparts=3", None);
        parse_test(
            "state=loading",
            Some(Load {
                state: "loading".into(),
                ..Load::default()
            }),
        );
        parse_test(
            " state = loading \n parts = 3 ",
            Some(Load {
                state: "loading".into(),
                parts: 3,
                ..Load::default()
            }),
        );
        parse_test(
            "state=loading\nparts=abc",
            Some(Load {
                state: "loading".into(),
                parts: 0,
                ..Load::default()
            }),
        );
        parse_test(
            "state=loading\r\nparts=2\r\n",
            Some(Load {
                state: "loading".into(),
                parts: 2,
                ..Load::default()
            }),
        );
        parse_test(
            "state=a=b",
            Some(Load {
                state: "a=b".into(),
                ..Load::default()
            }),
        );
        parse_test(
            "state=loading\nunknown=42",
            Some(Load {
                state: "loading".into(),
                ..Load::default()
            }),
        );

        // load_message edge cases
        let load_none = Load {
            state: "done".into(),
            ..Load::default()
        };
        assert!(
            load_message(&load_none).is_none(),
            "load_message with state done"
        );

        let load_none_empty = Load {
            state: "".into(),
            ..Load::default()
        };
        assert!(
            load_message(&load_none_empty).is_none(),
            "load_message with empty state"
        );

        let load_simple = Load {
            state: "loading".into(),
            ..Load::default()
        };
        let expected_simple = "Unpacking the photo service (once after setup or an update)…";
        assert_eq!(
            load_message(&load_simple).unwrap(),
            expected_simple,
            "load_message simple"
        );

        let load_part = Load {
            state: "loading".into(),
            parts: 3,
            ..Load::default()
        };
        let expected_part = "Unpacking the photo service (once after setup or an update)…";
        assert_eq!(
            load_message(&load_part).unwrap(),
            expected_part,
            "load_message without sizes"
        );

        let load_full = Load {
            state: "loading".into(),
            part: 1,
            parts: 2,
            bytes_done: 500_000_000,
            bytes_total: 2_000_000_000,
        };
        let expected_full =
            "Unpacking the photo service: 25% done (once after setup or an update)…";
        assert_eq!(
            load_message(&load_full).unwrap(),
            expected_full,
            "load_message full"
        );

        // detail edge cases (only when the load-status file does not exist)
        if !Path::new(LOAD_STATUS).exists() {
            let detail_cases: [(u64, &str); 9] = [
                (0, "Starting the photo service…"),
                (59, "Starting the photo service…"),
                (60, "Starting the photo service…"),
                (119, "Starting the photo service…"),
                (179, "Starting the photo service…"),
                (
                    180,
                    "Still starting: the first start sets up the photo database. This can take a few minutes more.",
                ),
                (
                    600,
                    "Still starting: the first start sets up the photo database. This can take a few minutes more.",
                ),
                (
                    3600,
                    "Still starting: the first start sets up the photo database. This can take a few minutes more.",
                ),
                (
                    u64::MAX,
                    "Still starting: the first start sets up the photo database. This can take a few minutes more.",
                ),
            ];

            for (sec, expected_start) in &detail_cases {
                let res = detail(*sec);
                assert!(!res.is_empty(), "detail({}) empty", sec);
                if *sec < 180 {
                    assert_eq!(res, *expected_start, "detail({}) mismatch", sec);
                    assert!(res.ends_with('…'), "detail({}) missing ellipsis", sec);
                } else {
                    assert!(
                        res.starts_with("Still starting"),
                        "detail({}) missing prefix",
                        sec
                    );
                    assert!(res.ends_with('.'), "detail({}) missing period", sec);
                }
            }
        }
    }

    #[test]
    fn the_database_gets_checksums_and_is_never_lost_on_the_way() {
        use super::{Path, checksums_again, fs};
        let d = std::env::temp_dir().join(format!("alp-pg-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let (pg, new, old) = (
            d.join("postgres"),
            d.join("postgres.new"),
            d.join("postgres.old"),
        );
        let fill = |p: &Path, t: &str| {
            fs::create_dir_all(p).unwrap();
            fs::write(p.join("PG_VERSION"), t).unwrap();
        };
        let is = |t: &str| {
            assert_eq!(fs::read_to_string(pg.join("PG_VERSION")).unwrap(), t);
            assert!(!new.exists() && !old.exists());
        };
        let copy = |from: &Path, to: &Path| {
            fs::create_dir_all(to).unwrap();
            fs::copy(from.join("PG_VERSION"), to.join("PG_VERSION"))
                .map(|_| ())
                .map_err(|e| e.to_string())
        };
        // Nothing there: nothing is made (a new gallery, or a restore).
        fs::create_dir_all(&d).unwrap();
        checksums_again(&d, &|_| true, &copy).unwrap();
        assert!(!pg.exists());
        // The copy failed (a full disk): the database stays.
        fill(&pg, "a");
        let full = |_: &Path, to: &Path| {
            fs::create_dir_all(to).unwrap();
            Err("no space".to_string())
        };
        assert!(checksums_again(&d, &|_| true, &full).is_err());
        is("a");
        checksums_again(&d, &|_| true, &full).unwrap();
        fs::remove_file(d.join("postgres.kept")).unwrap();
        checksums_again(&d, &|_| true, &copy).unwrap();
        is("a");
        // It has them already: not copied.
        checksums_again(&d, &|_| false, &full).unwrap();
        // Cut half way through the copy, then between the two names.
        fill(&new, "half");
        checksums_again(&d, &|_| false, &full).unwrap();
        is("a");
        fs::rename(&pg, &old).unwrap();
        fill(&new, "a");
        checksums_again(&d, &|_| false, &full).unwrap();
        is("a");
        // An empty folder in its place is not the database.
        fs::rename(&pg, &old).unwrap();
        fs::create_dir(&pg).unwrap();
        checksums_again(&d, &|_| false, &full).unwrap();
        is("a");
        let _ = fs::remove_dir_all(&d);
    }
}
