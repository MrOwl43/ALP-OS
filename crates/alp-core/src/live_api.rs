// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/api/v1/live/...` for ALP-OS Live (contract: docs/plans/live-alpha-api.md).
//! The logic is in the `alp-live` crate, shared with `alpctl`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alp_live::fail::Fail;
use alp_live::importjob::Choice;
use alp_live::repair::Repair;
use alp_live::wipe::Mode as WipeMode;
use alp_live::{
    admin, archive, bin_files, chain, clock, diskadd, disks, display, events, export, format,
    immich, immich_restore, importjob, index, job, live, name, pairing, phonekeys, phonelogin,
    plug, pool, poolcheck, prefs, qr, reboot_schedule, recovery, repair, secret, secret_move,
    sysbackup, update, wifi, wifidriver,
};
use serde_json::{Value, json};

use crate::board::Board;
use crate::console::{Body, Request, Response};
use crate::live_admin_shell;
use crate::live_faces;
use crate::live_fileman;
use crate::live_files;
use crate::live_install;
use crate::live_media;
use crate::live_ml;
use crate::live_room::{self, Room, UploadPause};
use crate::live_secret;
use crate::live_target;
use crate::live_terminal;
use crate::live_tunnel;
use crate::live_user_shell;
use crate::live_wall;

const PREFIX: &str = "/api/v1/live/";
/// Seconds an Immich answer is reused by `GET state` (it is polled often).
const IMMICH_CACHE: Duration = Duration::from_secs(5);
/// The screen locks by itself after this long without activity (owner
/// decision 8: idle auto-lock).
const COOKIE: &str = "alp_console";

/// The console session: one browser (the kiosk) signed in with the admin
/// password. The token lives in alpd's memory only; a restart locks.
#[derive(Default)]
struct Console {
    token: Option<zeroize::Zeroizing<String>>,
    last: Option<Instant>,
}

/// Longest time without use that the console stays signed in while the
/// setup screens are not finished.
const SETUP_IDLE: Duration = Duration::from_secs(60 * 60);

/// "Lock after" for the console: the person's choice, or at least
/// SETUP_IDLE while setup is not finished.
fn console_idle(chosen: Duration, in_setup: bool) -> Duration {
    if in_setup {
        chosen.max(SETUP_IDLE)
    } else {
        chosen
    }
}

/// Seconds without progress after which a job says it is still waiting
/// for the disk.
const STILL_WORKING: u64 = 60;

#[derive(Debug, Clone)]
struct Job {
    id: &'static str,
    /// `running`, `cancelling`, `done`, `failed` or `cancelled`.
    state: &'static str,
    step: String,
    message: String,
    percent: Option<u8>,
    error: Option<Fail>,
    done_bytes: Option<u64>,
    total_bytes: Option<u64>,
    bytes_per_second: Option<u64>,
    seconds_left: Option<u64>,
    started: Instant,
    /// Last time the job moved (any update).
    moved: Instant,
    /// Set by `archive/cancel`; the job stops at its next check.
    cancel: Arc<AtomicBool>,
    /// Goes on to its end: Stop is not offered.
    whole: bool,
}

impl Job {
    fn start(id: &'static str, step: &str, message: &str, percent: Option<u8>) -> Self {
        Self {
            id,
            state: "running",
            step: step.into(),
            message: message.into(),
            percent,
            error: None,
            done_bytes: None,
            total_bytes: None,
            bytes_per_second: None,
            seconds_left: None,
            started: Instant::now(),
            moved: Instant::now(),
            cancel: Arc::new(AtomicBool::new(false)),
            whole: false,
        }
    }

    /// Stop does something at this point.
    fn can_stop(&self) -> bool {
        !self.whole && self.id == "archive.create"
    }

    /// Still working (also while stopping after a cancel).
    fn running(j: &Option<Self>) -> bool {
        j.as_ref()
            .is_some_and(|j| j.state == "running" || j.state == "cancelling")
    }

    fn apply(&mut self, u: &job::Update) {
        self.step = u.step.into();
        self.message.clone_from(&u.message);
        self.percent = Some(u.percent);
        self.done_bytes = u.done_bytes;
        self.total_bytes = u.total_bytes;
        self.bytes_per_second = u.bytes_per_second;
        self.seconds_left = u.seconds_left();
        self.moved = Instant::now();
    }

    /// Computed when asked, so it changes every second even while the disk
    /// keeps the job waiting: `seconds_since_progress` grows then.
    fn json(&self) -> Value {
        let quiet = self.moved.elapsed().as_secs();
        let message = if self.state == "running"
            && quiet >= STILL_WORKING
            && !self.id.starts_with("power.")
            // Waits for the router, not for a disk (audit K002-08).
            && !self.id.starts_with("wifi.")
        {
            format!(
                "Still working: the disk has not answered for {}. Keep it plugged in{}.",
                job::about(quiet)
                    .replace("about ", "")
                    .replace("less than a minute", "a minute"),
                if self.can_stop() {
                    ", or press Cancel"
                } else {
                    ""
                }
            )
        } else {
            self.message.clone()
        };
        json!({"id": self.id, "state": self.state, "step": self.step,
               "message": message, "percent": self.percent,
               "bytes_done": self.done_bytes, "bytes_total": self.total_bytes,
               "bytes_per_second": self.bytes_per_second, "seconds_left": self.seconds_left,
               "seconds_running": self.started.elapsed().as_secs(),
               "seconds_since_progress": self.moved.elapsed().as_secs(),
               "can_cancel": self.state == "running" && self.can_stop(),
               "error": self.error.as_ref().map(fail_json)})
    }

    /// Plain-text status for `alpctl live diag` (no secrets).
    fn text(&self) -> String {
        format!(
            "job: {}\nstate: {}\nstep: {}\npercent: {:?}\nmessage: {}\nbytes: {:?} of {:?}\nspeed (bytes/s): {:?}\nseconds running: {}\nseconds since progress: {}\nerror: {}\n",
            self.id,
            self.state,
            self.step,
            self.percent,
            self.message,
            self.done_bytes,
            self.total_bytes,
            self.bytes_per_second,
            self.started.elapsed().as_secs(),
            self.moved.elapsed().as_secs(),
            self.error.as_ref().map_or_else(
                || "none".to_string(),
                |e| format!("{} {} {}", e.key, e.code.unwrap_or("-"), e.message)
            ),
        )
    }
}

#[derive(Default, Clone)]
struct ImmichCache {
    at: Option<Instant>,
    state: Value,
    phone: Value,
    /// When alpd first saw Immich starting (T21).
    starting_since: Option<Instant>,
    /// Last time alpd started a stopped `alp-immich.service` itself.
    kicked: Option<Instant>,
    /// The unpack's last progress (part, bytes done) and when it changed.
    load_moved: Option<((u64, u64), Instant)>,
    /// How often [`ImmichCache::look_again`] was asked for.
    asked: u64,
}

impl ImmichCache {
    /// Something changed: what is known is old now, also what a refresh that
    /// is under way (it can take ten seconds) is about to say.
    fn look_again(&mut self) {
        self.at = None;
        self.asked += 1;
    }

    /// What a refresh that began with a copy of this found out. Older than
    /// the last change it is dropped, and the next refresh follows at once:
    /// "Restart gallery" was undone by it.
    fn answered(&mut self, c: ImmichCache) {
        if c.asked == self.asked {
            *self = c;
        } else {
            self.kicked = self.kicked.max(c.kicked);
        }
    }
}

/// A busy unpack with no new finished layer for this long is stuck (one
/// big layer on a slow stick can take many minutes, so longer than the
/// 10 minutes of a start that shows nothing).
const LOAD_STALL_SECS: u64 = 1800;

/// Has the unpack's progress changed since `prev`? Updates `prev`; the
/// time since the last change (zero at a change). An unpack that shows no
/// progress for [`LOAD_STALL_SECS`] is stuck, not busy (owner's 0.2.92
/// test: "loaded for over an hour").
fn load_idle_for(
    prev: &mut Option<((u64, u64), Instant)>,
    key: (u64, u64),
    now: Instant,
) -> Duration {
    match prev {
        Some((k, t)) if *k == key => now.duration_since(*t),
        _ => {
            *prev = Some((key, now));
            Duration::ZERO
        }
    }
}

/// Whether the family account still has to get its password (one nobody
/// sees; the ALP-OS Password is never given to the photo service, audit
/// 0.2.89 H4).
/// Taken by the worker.
#[derive(Default)]
struct FamilySync {
    pending: Mutex<bool>,
    worker: AtomicBool,
    /// One change of the family account at a time (the worker and
    /// `phone/pair` would otherwise each make a key and delete the other's).
    busy: Mutex<()>,
    /// Why the last try was refused, for the gallery's waiting screen.
    last_error: Mutex<Option<String>>,
}

impl FamilySync {
    /// Give the family account its password (once; nothing if it has
    /// it already).
    fn apply(&self) -> Result<(), Fail> {
        let _one = lock(&self.busy);
        if immich::family_ready() {
            return Ok(());
        }
        immich::set_family_password()
    }
}

/// Starting this long (or failed): the gallery is "not starting" and the
/// screen offers Restart gallery (UX strategy 0.2.89).
const GALLERY_STUCK_SECS: u64 = 600;

/// The `immich` block when there is little room: new photos are refused
/// while the gallery goes on, or the photo service is stopped (`paused`).
fn with_room(mut immich: Value, room: Room) -> Value {
    if room == Room::Enough {
        return immich;
    }
    let full = fail_json(&Fail::new(
        "space.full",
        "There is no room left, so new photos are not saved for now. Make room or use a bigger disk.",
    ));
    if room == Room::Stopped {
        return json!({"state": "paused", "error": full});
    }
    // Its own fault is told first.
    if immich["error"].is_null() {
        immich["error"] = full;
    }
    immich
}

/// Why no phone can be paired now (owner's 0.2.95 test: a phone paired
/// before the photo service was up and never got its password): pairing
/// starts only when the service answers and the family account is ready.
/// `gallery` is the cached `immich` block; `None`: pairing may start.
fn gallery_wait(
    paused: bool,
    gallery: &Value,
    family_ready: bool,
    family_refused: bool,
) -> Option<Fail> {
    if paused {
        return Some(Fail::new(
            "space.full",
            "There is no room left, so phones cannot save photos now. Make room or use a bigger disk.",
        ));
    }
    // Waits for the person, not for the gallery (ADR 0025).
    if gallery["restore_ask"] == true {
        return Some(Fail::new(
            "pair.gallery_ask",
            "Your old gallery was found on the disk. Choose on Home (after setup) whether to bring it back. The code for your phone shows after that.",
        ));
    }
    match gallery["state"].as_str() {
        Some("ready") if family_ready => None,
        // Up, but the family account was refused (tried again by itself):
        // "still starting" would be wrong, and could stay for good.
        Some("ready") if family_refused => Some(Fail::new(
            "pair.password_late",
            "The gallery is running, but it has not made the password for your phone yet. This computer tries again every 30 seconds, and the code for your phone shows as soon as it works. If this stays for 10 minutes, press Restart gallery on the gallery page (after setup).",
        )),
        state if state == Some("failed") || gallery["stuck"].as_bool() == Some(true) => {
            Some(Fail::new(
                "pair.gallery_stopped",
                "The gallery did not start. Finish setup, then press Restart gallery on the gallery page. The code for your phone shows once the gallery is ready.",
            ))
        }
        _ => Some(Fail::new(
            "pair.gallery_starting",
            "The gallery is still starting. This can take several minutes after the first start or an update. The code for your phone shows as soon as it is ready.",
        )),
    }
}

/// What an approved phone's status answer adds. Signing in needs the photo
/// service: say how it is, so the app can wait instead of looping on 503.
/// `sign_in` lets the app sign in by itself: the answer goes over the
/// pinned connection to the one phone that holds this request's id and was
/// approved on the screen; the password is never in the QR.
fn approved_extras(v: &mut Value, gallery: &Value, phone_pw: Option<&str>) {
    let st = &gallery["state"];
    v["photo_service"] = if st.is_null() {
        json!("unknown")
    } else {
        st.clone()
    };
    if let Some(p) = phone_pw {
        v["sign_in"] = json!({"email": immich::FAMILY_EMAIL, "password": p});
    }
}

/// What a phone's sign-in tells the photo service about the phone (it names
/// the session after it, `getUserAgentDetails`, v3.3.3) and the connection.
const PHONE_HEADERS: [&str; 6] = [
    "user-agent",
    "devicemodel",
    "devicetype",
    "x-real-ip",
    "x-forwarded-for",
    "x-forwarded-proto",
];

/// How long the family worker waits after a refused try.
const FAMILY_RETRY: Duration = Duration::from_secs(30);

/// How long a new recovery code waits for its words to be confirmed.
/// Writing 12 words down carefully can take a while (0.2.7 laptop test:
/// the check failed with "no new code is waiting"), so half an hour.
const RECOVERY_PENDING_FOR: Duration = Duration::from_secs(30 * 60);
/// Wrong confirmations before a pending code is thrown away.
const RECOVERY_COMMIT_TRIES: u8 = 5;

/// A recovery code made by `recovery/create`, waiting for `recovery/commit`.
struct PendingRecovery {
    made: Instant,
    /// When it was asked for; making it can take minutes.
    asked: Instant,
    words: zeroize::Zeroizing<Vec<String>>,
    /// The positions (1 to 15) the user must type back, chosen here.
    ask: [usize; 3],
    tries: u8,
    /// Typed back and the valid code now; only the old one is not removed
    /// yet ([`recovery::OLD_LEFT`]). Never thrown away any more.
    confirmed: bool,
    /// Words existed when this code was made: saving it replaces them (the
    /// owner is warned; first words, as in setup, are no news).
    replaces: bool,
}

/// The storage seam of the recovery code (`archive` in alpd).
#[derive(Clone, Copy)]
struct RecoveryStore {
    has: fn() -> bool,
    bind: fn(&str) -> Result<(), String>,
    commit: fn() -> Result<(), String>,
    cancel: fn(),
    /// Removes the kept check of the words (ADR 0054), before a commit.
    check_drop: fn() -> Result<(), String>,
    /// Keeps the check of the committed words, after a commit.
    check_write: fn(&[String]) -> Result<(), String>,
}

const ARCHIVE_RECOVERY: RecoveryStore = RecoveryStore {
    has: archive::has_recovery,
    bind: recovery::bind,
    commit: recovery::commit,
    cancel: recovery::cancel,
    check_drop: index::words_check_remove,
    check_write: index::words_check_write,
};

/// The calls behind `password/change` (ADR 0054; replaced in unit tests).
#[derive(Clone, Copy)]
struct PasswordChange {
    /// What the change asks for, from "has recovery words".
    mode: fn(bool) -> Result<index::ChangeMode, Fail>,
    /// Do these (position, word) pairs match the kept check?
    words: fn(&[(usize, &str)]) -> bool,
    /// Does this recovery secret open the archive's recovery slots?
    all: fn(&str) -> Result<bool, String>,
    /// Applies the new password everywhere (`current`: the current
    /// password, when the mode asked for it).
    apply: fn(&str, Option<&str>) -> Result<(), Fail>,
}

const SYSTEM_PASSWORD_CHANGE: PasswordChange = PasswordChange {
    mode: index::change_mode,
    words: |typed| index::words_check().is_some_and(|c| c.verify(typed)),
    all: archive::check_recovery,
    apply: apply_password_change,
};

/// `m`, or `None` when it is not free within `wait`.
fn lock_within<T>(m: &Mutex<T>, wait: Duration) -> Option<std::sync::MutexGuard<'_, T>> {
    let start = Instant::now();
    loop {
        match m.try_lock() {
            Ok(g) => return Some(g),
            Err(std::sync::TryLockError::Poisoned(e)) => return Some(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) if start.elapsed() < wait => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(std::sync::TryLockError::WouldBlock) => return None,
        }
    }
}

/// Held by a password change, by a sign-in's key work (ADR 0054) and by
/// Start over while it erases the index and forgets the old setup.
static PASSWORD_CHANGE: Mutex<()> = Mutex::new(());

/// How long the three positions of a password change stay the same
/// without use (ADR 0054). A wrong answer keeps them.
const CHANGE_POSITIONS_FOR: Duration = Duration::from_secs(30 * 60);

/// The new password everywhere it is used (ADR 0054), after the words or
/// the current password were checked: the index first (a new slot, tested,
/// before the old one goes), then the maintenance login, the folder
/// archive's password file and the archive disks' password slots. Never
/// logs a secret.
fn apply_password_change(new: &str, current: Option<&str>) -> Result<(), Fail> {
    // One change at a time, never next to a sign-in's key work; a second
    // change waits for nobody: it is refused.
    // After a sign-in that work takes a few seconds, and somebody may go
    // straight to this page: those are waited for.
    let _change = match lock_within(&PASSWORD_CHANGE, Duration::from_secs(8)) {
        Some(g) => g,
        None => {
            return Err(Fail::new(
                "password.change_busy",
                "The password is being changed already. Please wait a moment.",
            ));
        }
    };
    index::change_password(new, current)?;
    eprintln!("alpd: the ALP-OS Password was changed");
    if let Err(e) = admin::set_password(new) {
        eprintln!("alpd: maintenance login not changed yet: {e}");
    }
    archive::password_changed();
    pool::password_changed();
    let typed = zeroize::Zeroizing::new(new.to_string());
    std::thread::spawn(move || {
        if let Err(e) = archive::bind_password_if_current(&typed) {
            eprintln!("alpd: password reopening not changed yet: {e}");
        }
        // ADR 0041: every disk's password slot follows (added and tested
        // before the old one goes); the next sign-in retries a failure.
        if let Err(e) = pool::password_sync(&typed, false) {
            eprintln!("alpd: password key on the archive disks not changed yet: {e}");
        }
    });
    events::record(events::Event {
        at: events::now(),
        kind: "password.change",
        disk: String::new(),
        size_bytes: 0,
        mode: None,
        fs: None,
        result: "done",
        code: None,
    });
    Ok(())
}

/// The scheduled restart's timer, as these settings say (ADR 0053).
fn set_reboot_schedule(p: &prefs::Prefs) {
    let zone = p.time_zone.as_deref();
    match reboot_schedule::apply(p.reboot.as_ref(), zone) {
        Ok(()) => {
            if let Some(s) = &p.reboot {
                eprintln!("alpd: scheduled restart: {}", s.on_calendar(zone));
            }
        }
        Err(e) => eprintln!("alpd: scheduled restart not set: {e}"),
    }
}

/// alpd's settings as their backup on the archive reads them and takes
/// them back (ADR 0041).
struct KeptSettings {
    prefs: Arc<Mutex<prefs::Prefs>>,
    file: std::path::PathBuf,
}

impl KeptSettings {
    fn with<R>(&self, f: impl FnOnce(&sysbackup::Settings) -> R) -> R {
        f(&sysbackup::Settings {
            now: &|| lock(&self.prefs).backup_json(),
            take_back: &|kept| self.take_back(kept),
            phones: &|| phonekeys::kept(lock(&self.prefs).remote_access),
            phones_back: &|kept| self.phones_back(kept),
        })
    }

    /// Phones paired before go on without pairing again. Whatever fails
    /// here is only logged: they can be paired again.
    fn phones_back(&self, kept: &Value) {
        let back = match phonekeys::take_back(kept) {
            Ok(Some(b)) => b,
            Ok(None) => {
                eprintln!("alpd: phones are paired with this system; those from before stay out");
                return;
            }
            Err(e) => {
                eprintln!("alpd: the phones from before must be paired again: {e}");
                return;
            }
        };
        eprintln!("alpd: phones paired before can connect again");
        if let Some(relay) = back.remote.filter(|_| live_tunnel::available()) {
            let _write = lock(&PREFS_WRITE);
            let mut next = lock(&self.prefs).clone();
            next.remote_access = true;
            next.remote_relay = relay;
            match next.save_to(&self.file) {
                Ok(()) => *lock(&self.prefs) = next,
                Err(e) => eprintln!("alpd: remote access stays off: {e}"),
            }
        }
        // The certificate, nginx and the tunnel take the keys; slow, and
        // the backup's lock is held here.
        std::thread::spawn(|| {
            if live_tunnel::available() {
                // `watch_tunnel` starts it again with the key from before.
                live_tunnel::stop();
            }
            let _ = immich::certificate_for(&live::addresses(&live::ports()));
            if let Err(e) = pairing::write_map() {
                eprintln!("alpd: device allowlist: {}", e.message);
            }
            // The list from the backup may lack phones that are connected.
            systemctl(&["try-restart", "nginx.service"]);
        });
    }

    fn take_back(&self, kept: &Value) -> Result<(), String> {
        let next = {
            let _write = lock(&PREFS_WRITE);
            let now = lock(&self.prefs).clone();
            let mut next = now.clone();
            next.take_back(kept);
            if next == now {
                return Ok(());
            }
            next.save_to(&self.file)?;
            *lock(&self.prefs) = next.clone();
            next
        };
        if next.reboot.is_some() {
            set_reboot_schedule(&next);
        }
        alp_live::scroll::apply(next.natural_scrolling);
        Ok(())
    }

    fn password_typed(&self, pw: &str) {
        if let Err(e) = self.with(|s| sysbackup::password_typed(pw, s)) {
            eprintln!("alpd: settings' backup: {e}");
        }
    }
}

/// `POST install/words`: the words waiting to be written down (setup v3,
/// encrypting only), in the shape of `recovery/create`'s answer.
fn install_words() -> Result<Response, Fail> {
    live_target::words(|code, ask| {
        let phrase = code.phrase();
        let qr_text = code.qr_text();
        Response::json(
            200,
            &json!({"words": code.words(), "recovery_key": phrase.as_str(),
                    "qr_text": qr_text.as_str(), "qr_svg": qr::svg(&qr_text),
                    "check": ask}),
        )
    })
}

/// Three different positions out of the 12 words (kernel randomness), in order.
fn recovery_positions() -> Result<[usize; 3], Fail> {
    use std::io::Read;
    let mut picked: Vec<usize> = Vec::with_capacity(3);
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .map_err(|e| Fail::new("internal", format!("No random numbers: {e}")))?;
    // 240 = 20 × 12: no bias. 16 bytes leave three usable ones but with a
    // chance of about 1e-9; draw again then.
    for &x in b.iter().filter(|&&x| x < 240) {
        let n = usize::from(x) % recovery::WORDS + 1;
        if !picked.contains(&n) {
            picked.push(n);
        }
        if picked.len() == 3 {
            picked.sort_unstable();
            return Ok([picked[0], picked[1], picked[2]]);
        }
    }
    recovery_positions()
}

/// Key of the reset confirmation in [`format::Confirms`] (not a disk id).
const RESET_CONFIRM_ID: &str = "reset:everything";
/// The same for deleting the Secret folder.
const SECRET_CONFIRM_ID: &str = "secret:delete";
/// What a Start over token that keeps the archive is bound to: never the
/// same as an erase (owner decision 2026-12-21).
const RESET_KEEP_BINDING: &str = "reset:keep-archive";

pub struct Live {
    /// The hardware check, made in the background at start
    /// ([`Live::watch_hardware`]): alpd answers before it is done (T28).
    hardware: Arc<Mutex<Value>>,
    /// `system.battery`, read in the background: a laptop's battery
    /// (ACPI) can take long to answer, and the state must not wait for it.
    battery: Arc<Mutex<Value>>,
    /// The connected Wi-Fi network, asked of iwd in the background: a busy
    /// iwd held the state up to the `iwctl` limit (T28).
    ssid: Arc<Mutex<Option<String>>>,
    chain: chain::Store,
    wifi_job: Mutex<Option<Job>>,
    /// Installing or removing a Wi-Fi driver (ADR 0042).
    driver_job: Mutex<Option<Job>>,
    /// The graphics card for smart search (ADR 0060).
    cards: cards::Cards,
    archive_job: Mutex<Option<Job>>,
    /// Updates in place (ADR 0026): what the last check found, and the job
    /// of a check or of writing a new version.
    update: Mutex<UpdateCache>,
    networks: Mutex<Vec<wifi::Network>>,
    immich: Mutex<ImmichCache>,
    /// Openings of the archive tried again.
    late: Mutex<Late>,
    tries: Mutex<Tries>,
    /// Wrong tries of the Secret folder's own password.
    secret_tries: Mutex<Tries>,
    /// Wrong chain codes (owner decision 2026-10-24: joins are rate-limited).
    join_tries: Mutex<Tries>,
    /// Immich stopped because the index or the archive is full.
    /// How much room there is ([`live_room`]): refused uploads, or the photo
    /// service stopped.
    room: Mutex<Room>,
    upload_pause: UploadPause,
    low_percent: u64,
    /// Archive, phone and chain calls need the unlocked index, and most
    /// calls a signed-in console (false only in unit tests).
    require_index: bool,
    console: Mutex<Console>,
    /// Has the open archive a recovery key? (cached: `luksDump` per poll.)
    recovery: Arc<Board<bool>>,
    /// The state answers, for a locked and for a signed-in screen: looked
    /// up by one thread each, never by the request itself ([`Board`]).
    states: [Arc<Board<Whole>>; 2],
    /// The Secret folder's part alone, for when the whole answer is late.
    secret_now: Arc<Board<Whole>>,
    /// A new recovery code shown but not yet confirmed (T42): its words
    /// live only here, so a restart forgets it and the old code stays.
    pending_recovery: Mutex<Option<PendingRecovery>>,
    /// Held while a recovery code is made, kept or thrown away: that writes
    /// each disk's key slots, and the state must not wait for it as it would
    /// for `pending_recovery` (review 2026-12-25, R13). Taken first.
    recovery_work: Mutex<()>,
    /// The last pending code ran out of time (thrown away on a state poll),
    /// so a late check says so instead of "no new code is waiting".
    recovery_expired: AtomicBool,
    /// One-time format confirmations (review R4), dropped at lock and sign-in.
    confirms: Mutex<format::Confirms>,
    /// 0.2.89 (review S1): "Delete everything" needs the single-use
    /// last-chance token from `POST reset/confirm`. On in production (audit
    /// H1: fail closed); both clients fetch the token at the final slide.
    require_reset_confirm: bool,
    /// The archive disk's own health from the last background check
    /// (`healthy`, `wear`, `failing`; None: unknown). Set and cleared only
    /// by that check (review R7); no answer keeps what the disk said last.
    archive_health: Mutex<Option<&'static str>>,
    /// The storage calls behind the recovery code (replaced in unit tests).
    rec: RecoveryStore,
    /// The calls behind `password/change` (replaced in unit tests).
    pwc: PasswordChange,
    /// The three positions a password change asks for, and when they were
    /// last used (ADR 0054).
    change_ask: Mutex<Option<(Instant, [usize; 3])>>,
    /// Checks the admin password (`index::check`; replaced in unit tests).
    password_ok: fn(&str) -> Result<(), Fail>,
    /// Deletes the archive and the index (`reset_everything`; replaced in
    /// unit tests).
    /// It takes the disk plan confirmed (review S4, `None` without a pool or
    /// when keeping), how the archive is erased too (`None`: kept) and the
    /// job's progress.
    wipe: ResetFn,
    /// Formats an external disk (`format_disk`, T49; replaced in unit
    /// tests). Returns the method used.
    format: FormatFn,
    /// The read-only disk check (replaced in unit tests).
    check: CheckFn,
    /// Serious encryption chosen (`index::serious`; replaced in unit tests).
    serious: fn() -> bool,
    family: Arc<FamilySync>,
    /// The ordered shutdown (`power/off`, T15).
    power_job: Mutex<Option<Job>>,
    /// Phone pairing (ADR 0017): window, token and waiting requests.
    pairing: Mutex<pairing::Pairing>,
    /// Console preferences (T56), kept in `prefs_file` on the stick.
    prefs: Arc<Mutex<prefs::Prefs>>,
    prefs_file: std::path::PathBuf,
    /// Moves the system clock for `clock/base` (`clock::set_base`;
    /// replaced in unit tests).
    clock_set: fn(Option<&str>) -> Result<(), String>,
    /// The same for `clock/hand` (`clock::set_hand`).
    clock_hand: fn(Option<u64>, bool) -> Result<Option<i64>, clock::NotSet>,
    /// An unconfirmed screen mode change (T56).
    display_pending: Mutex<Option<DisplayPending>>,
    /// The resolution alpd set last, and on which screen (its EDID identity),
    /// until the console starts again.
    mode_now: Mutex<Option<(prefs::Mode, Option<String>)>>,
    /// Runs `wlr-randr` (`display::randr`; replaced in unit tests).
    randr: fn(&[String]) -> Result<String, String>,
    /// How long a new screen mode waits for "keep" (15 s).
    revert_after: Duration,
    /// Settings > Network (ADR 0045): kept settings and a waiting change.
    net: network::Net,
    /// The built-in screen's brightness (ADR 0059).
    panel: screen::Panel,
    /// Keyboard layouts and a change being tried (ADR 0059).
    keyboard: keyboard::Keyboard,
    /// The volume and where the sound plays (ADR 0059).
    speakers: speakers::Speakers,
}

/// Held while the settings are changed and written to the stick; `prefs`
/// itself only for a moment. Every request looks at them, and a slow stick
/// takes its time (review 2026-12-25, R16). Taken before `prefs`.
static PREFS_WRITE: Mutex<()> = Mutex::new(());

/// How long a request waits for the disks and services behind the state.
/// Under the 20 s after which the screen gives up and asks again.
const STATE_WAIT: Duration = Duration::from_secs(if cfg!(test) { 10 } else { 8 });
/// The Secret folder's part looks at far less.
const SECRET_STATE_WAIT: Duration = Duration::from_secs(1);

/// What [`Live::whole`] looked up.
struct Whole {
    v: Value,
    /// The console session the Secret folder's part is for.
    by: Option<zeroize::Zeroizing<String>>,
}

/// Jobs in the Secret folder keep numbers only while it is not open.
fn hide_secret_jobs(v: &mut Value) {
    if v["secret"]["phase"] != "open" {
        live_secret::hide(&mut v["import"]);
        live_secret::hide(&mut v["export"]);
    }
}

/// A screen mode change waiting for `display/mode/keep`.
#[derive(Debug, Clone)]
struct DisplayPending {
    /// Tells the revert timer whether its change is still the pending one.
    serial: u64,
    output: String,
    back: prefs::Mode,
    new: prefs::Mode,
}

static DISPLAY_SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Wrong-password attempts (in memory; a restart resets them, which costs
/// the attacker a reboot each time).
#[derive(Default)]
struct Tries {
    failures: u32,
    wait_until: Option<Instant>,
}

impl Tries {
    /// As after `failures` wrong ones in a row, with the wait of the last.
    fn after(failures: u32) -> Self {
        let mut t = Tries::default();
        if failures > 0 {
            t.failures = failures - 1;
            t.failed();
        }
        t
    }

    /// Seconds to wait before the next try is allowed.
    fn wait(&self) -> u64 {
        self.wait_until
            .map_or(0, |t| t.saturating_duration_since(Instant::now()).as_secs())
    }

    fn failed(&mut self) {
        self.failures += 1;
        if self.failures >= 5 {
            let secs = 30u64
                .saturating_mul(1 << (self.failures - 5).min(7))
                .min(3600);
            self.wait_until = Some(Instant::now() + Duration::from_secs(secs));
        }
    }
}

/// The Secret folder answers on the screen's own socket only (ADR 0057):
/// any program on this computer can connect to a TCP port.
fn screen_only() -> Result<(), Fail> {
    if crate::console::on_tcp() {
        return Err(Fail::new("request.not_found", "Not found."));
    }
    Ok(())
}

/// Root's own terminal could read the open folder (ADR 0043): never both.
fn no_maintenance() -> Result<(), Fail> {
    if live_admin_shell::active() || live_admin_shell::at_a_console() {
        return Err(Fail::new(
            "secret.maintenance",
            "Close the maintenance terminal, or sign out of the maintenance login, first. It could read the open Secret folder.",
        ));
    }
    Ok(())
}

/// The longest a request waits for a new Secret folder; then it goes on
/// without one (the screen itself waits three minutes).
const SECRET_WAIT: Duration = Duration::from_secs(60);

/// "Too many tries": wait `wait` seconds (every password check).
fn wait_fail(wait: u64) -> Fail {
    let mut f = Fail::new(
        "password.wait",
        format!("Too many tries. Please wait {wait} seconds, then try again."),
    );
    f.retry_after = Some(wait);
    f
}

fn no_archive_for_phones() -> Fail {
    Fail::new(
        "pair.no_archive",
        "Choose the disk for your photos first. Phones can connect once your archive is set up and open.",
    )
}

/// `need_install`'s rule, pure: with an index, the first-start "setup"
/// state (no password yet) or an open index; a password that exists but
/// is not typed ("locked") is refused (review 0.2.88: the pre-password
/// disk list must never answer once a password exists).
fn setup_or_open(require_index: bool, lock_state: &str) -> Result<(), Fail> {
    if !require_index || matches!(lock_state, "setup" | "open") {
        Ok(())
    } else {
        Err(locked())
    }
}

/// Setup v3's install-target calls (live_target.rs): the helper they run
/// closes every alp-index / alp-pool-* mapping on the machine.
const INSTALL_TARGET: [&str; 4] = [
    "install/prepare",
    "install/words",
    "install/words/commit",
    "install/finish",
];

/// [`INSTALL_TARGET`]'s rule, pure: with an index, only while the stick is
/// still in setup (no password, no index or pool of its own).
fn stick_in_setup(require_index: bool, lock_state: &str) -> Result<(), Fail> {
    if !require_index || lock_state == "setup" {
        Ok(())
    } else {
        Err(Fail::new(
            "install.stick_set_up",
            "This stick is set up to keep running. Restart from a fresh ALP-OS stick to install.",
        ))
    }
}

fn locked() -> Fail {
    Fail::new(
        "locked",
        "Type your ALP-OS Password first to open your archive.",
    )
}

fn fail_json(f: &Fail) -> Value {
    let mut v = json!({"key": f.key, "message": f.message, "code": f.code, "level": f.level()});
    if let Some(i) = f.index {
        v["index"] = i.into();
    }
    if let Some(w) = f.retry_after {
        v["retry_after_seconds"] = w.into();
    }
    v
}

pub(crate) fn status_for(key: &str) -> u16 {
    match key {
        "chain.none" | "wifi.not_found" | "archive.not_found" => 404,
        "chain.exists"
        | "wifi.busy"
        | "wifi.no_device"
        | "archive.exists"
        | "archive.busy"
        | "setup.busy"
        | "archive.not_creating"
        | "archive.not_open"
        | "archive.not_closed"
        | "recovery.first"
        | "import.busy"
        | "import.nothing"
        | "import.unplugged"
        | "export.busy"
        | "export.nothing"
        | "update.busy"
        | "update.unsupported"
        | "update.none"
        | "update.fixed_start"
        | "restore.not_asked"
        | "update.running"
        | "network.offline" => 409,
        "archive.refused" => 422,
        "secret.none" => 404,
        "secret.locked" => 403,
        "secret.exists" | "secret.damaged" | "secret.look_only" | "secret.maintenance"
        | "secret.busy" | "secret.nothing" | "secret.move_busy" | "secret.move_waits" => 409,
        "secret.password_short" | "secret.password_letters" | "secret.password_same" => 422,
        "secret.slow" => 503,
        "secret.failed" | "secret.not_made" | "secret.made_locked" | "secret.not_deleted"
        | "secret.not_removed" => 500,
        "archive.forget" | "format.confirm_stale" | "archive.critical" => 409,
        "immich.starting" | "state.slow" => 503,
        "locked" | "index.exists" | "state.not_ready" => 409,
        "password.wrong" | "recovery.wrong" | "disk.locked" | "password.words_wrong" => 403,
        "password.change_none"
        | "password.change_again"
        | "password.change_busy"
        | "password.change_pending" => 409,
        "password.change_failed" => 500,
        "disk.open" | "encrypt.off" => 409,
        "prefs.invalid" | "setup.invalid" | "archive.name" => 422,
        "display.busy" | "display.no_pending" => 409,
        "clock.synced" | "clock.no_zone" | "clock.far" => 409,
        "log.none" | "log.no_drive" => 404,
        "log.read" => 500,
        "clock.sync" | "clock.not_set" => 500,
        "display.not_found" => 404,
        "display.unavailable" => 503,
        "display.failed" => 500,
        "disk.eject_failed" | "disk.rename_failed" => 500,
        "disk.rename_kind" | "disk.rename_name" => 422,
        "console.locked" => 401,
        "recovery.failed" => 500,
        "password.wait" | "chain.wait" => 429,
        "index.busy" => 409,
        "power.scheduled_skipped" => 409,
        "recovery.not_ready" | "recovery.old_archive" | "recovery.not_encrypted" => 409,
        "recovery.exists"
        | "recovery.no_pending"
        | "recovery.old_left"
        | "recovery.disk_missing" => 409,
        "recovery.expired" | "recovery.commit_gone" => 410,
        "recovery.commit_wrong" => 422,
        "disk.not_found" => 404,
        "disk.changed" => 409,
        "disk.refused" => 422,
        "media.not_found" => 404,
        "media.not_open" | "media.busy" => 409,
        "media.refused" | "media.type" | "export.disk" | "home.no_photos" => 422,
        "media.too_large" => 413,
        "media.failed" | "media.unreadable" => 500,
        "request.forbidden" => 403,
        "request.method" => 405,
        "request.not_found" => 404,
        "faces.missing" | "faces.not_in_review" => 404,
        "faces.busy" | "faces.changed" | "faces.off" => 409,
        "ml.busy" | "ml.unavailable" => 409,
        "ml.missing" => 404,
        "faces.picture" | "faces.failed" => 500,
        "phone.reset_gone" => 410,
        "terminal.running"
        | "terminal.no_password"
        | "pair.no_archive"
        | "pair.gallery_ask"
        | "pair.gallery_starting"
        | "pair.gallery_stopped"
        | "pair.password_late"
        | "space.full" => 409,
        "admin_shell.running" | "admin_shell.no_password" => 409,
        "admin_shell.unavailable" => 404,
        "admin_shell.failed" => 500,
        "user_shell.running" | "user_shell.no_password" | "user_shell.no_archive" => 409,
        "user_shell.unavailable" => 404,
        "user_shell.failed" => 500,
        "fileman.running" | "fileman.no_password" => 409,
        "fileman.gone" => 404,
        "fileman.change" | "fileman.windows" => 422,
        "fileman.failed" => 500,
        "admin_shell.pty" | "user_shell.pty" => 400,
        "tunnel.relay" | "tunnel.relay_unreachable" | "tunnel.not_checked" => 422,
        "tunnel.no_relay" | "tunnel.not_ready" | "tunnel.no_password" => 409,
        "tunnel.failed" => 500,
        "terminal.failed" | "console.tty2" | "archive.name_failed" => 500,
        "index.missing" => 404,
        "index.failed" => 500,
        "internal" | "immich.failed" | "reset.failed" => 500,
        "reset.installed"
        | "reset.pool"
        | "reset.disks"
        | "reset.running"
        | "reset.keep_unopenable"
        | "reset.keep_unknown" => 409,
        _ => 400,
    }
}

/// What the last update check found (ADR 0026).
#[derive(Default)]
struct UpdateCache {
    checked: bool,
    newer: Option<update::Newer>,
    error: Option<Fail>,
    job: Option<Job>,
}

impl UpdateCache {
    /// Refused while an update job runs.
    fn free(&self) -> Result<(), Fail> {
        if Job::running(&self.job) {
            return Err(Fail::new(
                "update.busy",
                "An update is already being checked or written.",
            ));
        }
        Ok(())
    }

    /// Start a job, unless one or an install runs: both use the start files
    /// on the stick, and the install has erased its disks by then.
    fn claim(&mut self, installing: bool, id: &'static str, message: &str) -> Result<Job, Fail> {
        self.free()?;
        if installing {
            return Err(Fail::new(
                "install.busy",
                "ALP-OS is being installed. Look for updates when it is finished.",
            ));
        }
        let job = Job::start(id, "update", message, None);
        self.job = Some(job.clone());
        self.error = None;
        Ok(job)
    }
}

/// [`update::supported`], asked at most every 30 seconds (it reads the
/// stick's partition table; the state is polled every second).
fn update_supported() -> bool {
    static CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut c = lock(&CACHE);
    match *c {
        Some((at, v)) if v || at.elapsed() < Duration::from_secs(30) => v,
        _ => {
            let v = update::supported();
            *c = Some((Instant::now(), v));
            v
        }
    }
}

fn err(f: &Fail) -> Response {
    Response::json(status_for(f.key), &json!({"error": fail_json(f)}))
}

/// `state.setup` (T09): `complete` is `finished` under the name the
/// `setup_progress` feature uses.
fn setup_json() -> Value {
    let done = archive::setup_done();
    json!({"finished": done, "complete": done, "skipped": archive::setup_skipped()})
}

/// What a `setup/progress` request asks for: the new skipped list (if
/// given) and whether setup is complete. Checked before anything is kept.
fn setup_request(b: &Value) -> Result<(Option<Vec<&'static str>>, bool), Fail> {
    let bad = || Fail::new("setup.invalid", "This setup progress is not valid.");
    let mut skipped = None;
    let mut complete = false;
    for (k, v) in b.as_object().ok_or_else(bad)? {
        match k.as_str() {
            "complete" => complete = v.as_bool().filter(|c| *c).ok_or_else(bad)?,
            "skipped" => {
                let names: Option<Vec<&str>> = v
                    .as_array()
                    .ok_or_else(bad)?
                    .iter()
                    .map(Value::as_str)
                    .collect();
                skipped = Some(names.and_then(archive::setup_steps_of).ok_or_else(bad)?);
            }
            _ => return Err(bad()),
        }
    }
    Ok((skipped, complete))
}

/// An encrypted archive whose recovery words nobody has: the setup does not
/// end before three of them were typed back.
fn words_owed(archive: &Value) -> bool {
    archive["state"] == "open"
        && archive["encrypted"] == true
        && archive["recovery"] != "set"
        // New words would be written to the one disk that is left.
        && archive["error"]["key"] != "archive.look_only"
}

fn setup_progress(b: &Value) -> Result<Response, Fail> {
    let (skipped, complete) = setup_request(b)?;
    if let Some(s) = skipped {
        archive::set_setup_skipped(&s).map_err(|e| Fail::new("internal", e))?;
    }
    if complete {
        archive::set_setup_done().map_err(|e| Fail::new("internal", e))?;
    }
    Ok(Response::json(200, &json!({"setup": setup_json()})))
}

fn body(req: &Request) -> Result<Body, Fail> {
    req.json()
        .ok_or_else(|| Fail::new("request.json", "The request is not valid JSON."))
}

fn field<'a>(v: &'a Value, k: &str) -> Result<&'a Value, Fail> {
    v.get(k)
        .ok_or_else(|| Fail::new("request.json", format!("The request misses \"{k}\".")))
}

/// An archive exists: Live's on a backup disk, or the installed system's
/// pool (ADR 0028). Both open through `alp-live-archive.service`.
fn archive_set_up() -> bool {
    archive::record().is_some() || pool::record().is_some()
}

/// The unit that opens Live's archive (and the installed system's pool).
pub(crate) const ARCHIVE_UNIT: &str = "alp-live-archive.service";

pub(crate) fn systemctl(args: &[&str]) {
    let _ = Command::new("systemctl").args(args).status();
}

fn systemctl_ok(args: &[&str]) -> bool {
    Command::new("systemctl")
        .args(args)
        .status()
        .is_ok_and(|s| s.success())
}

/// The index opened at start without a typed password (a planned
/// restart's one-time unlock, or an unprotected index): the archive and
/// Immich follow, as after the password.
fn index_opened_at_start() {
    systemctl(&["start", "alp-live-index.service"]);
    // Encrypting goes on after the password (unlock); the
    // stick must not be busy with the unpack then.
    if index::encrypt_step().is_none() {
        start_unpack();
    }
    if archive_set_up() {
        systemctl(&["start", "--no-block", "alp-live-archive.service"]);
        systemctl(&["start", "--no-block", immich::UNIT]);
    }
}

/// The index is open: unpack the photo service's images now, while setup
/// still asks for the backup disk (or the archive opens on a later boot).
/// Only the unpack; the photo service waits for the archive (ADR 0015
/// addendum 2026-12-14).
///
/// Not with a pool: the images live on it, so the unit would skip this start
/// (its `ExecCondition=`), and the archive's own start of it a moment later
/// would be merged into the skipped one. The photo service then ran without
/// the unit that undoes its binds, and the photo disks did not close. With a
/// pool the unit comes with the archive.
fn start_unpack() {
    if pool::record().is_some() {
        return;
    }
    systemctl(&["start", "--no-block", immich::IMAGES_UNIT]);
}

/// How long after setup's password the photo service's images wait for an
/// archive that nobody opens or makes ("Later").
const UNPACK_WAIT: Duration = Duration::from_secs(90);

/// After setup's password: the archive first, then the images (ADR 0081).
/// The archive was picked before the password, so it opens next; the unpack
/// writes 2.5 GB, and everything else read from the same stick waits for it.
/// An archive on a disk of its own also keeps the images there, often
/// unpacked already.
fn unpack_after_archive(live: &Arc<Live>) {
    let live = Arc::clone(live);
    std::thread::spawn(move || {
        let since = Instant::now();
        // Closed again (Start over, power off): nothing to unpack for.
        while index::is_open() {
            let busy = Job::running(&lock(&live.archive_job))
                || live_install::running()
                || pool::seed_waiting();
            if unpack_now(archive::is_open(), busy, since.elapsed()) {
                return start_unpack();
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

/// `busy`: an archive is being made or opened, or will be (a seed waits).
fn unpack_now(archive_open: bool, busy: bool, since: Duration) -> bool {
    !busy && (archive_open || since >= UNPACK_WAIT)
}

/// Seconds the photo service may take to stop at shutdown (its database
/// gets a clean stop in a few seconds; a slow USB disk needs more).
const IMMICH_STOP_SECS: u64 = 35;

/// Stops the photo service; true once it is stopped.
pub(crate) fn stop_gallery() -> bool {
    bounded("systemctl", &["stop", immich::UNIT], IMMICH_STOP_SECS) || {
        // The pod did not stop in time: end it, the database recovers from
        // its own log at the next start.
        bounded(
            "systemctl",
            &["kill", "--signal=SIGKILL", "user@50000.service"],
            5,
        );
        bounded("systemctl", &["stop", immich::UNIT], 5)
    }
}

/// Closes the archive; true once it is closed.
pub(crate) fn close_archive() -> bool {
    // The image store's bind of the pool's @immich/store holds the pool;
    // only this unit's stop undoes it (also for an archive made in this
    // session, which has no unit to stop it through).
    bounded("systemctl", &["stop", immich::IMAGES_UNIT], 20);
    let unit = bounded("systemctl", &["stop", ARCHIVE_UNIT], 20);
    // An archive made in this session is open without its unit. Not while
    // the unit's own close may still run (timed out).
    if unit && archive::is_open() {
        bounded("alpctl", &["live", "archive", "close"], 15);
    }
    unit && !archive::is_open()
}

/// Run a command, waiting at most `secs`; true when it ended well in time
/// (a late one is killed; a `systemctl` job it started goes on).
pub(crate) fn bounded(cmd: &str, args: &[&str], secs: u64) -> bool {
    bounded_code(cmd, args, secs) == Some(0)
}

/// One line for the system's log, in the order they come. `logger` can take
/// seconds, and whoever holds a lock must not wait for it (audit K001-09).
pub(crate) fn journal(tag: &'static str, msg: String) {
    use std::sync::{LazyLock, mpsc};
    static LINES: LazyLock<Mutex<mpsc::Sender<(&'static str, String)>>> = LazyLock::new(|| {
        let (line, lines) = mpsc::channel::<(&'static str, String)>();
        std::thread::spawn(move || {
            for (tag, msg) in lines {
                let _ = bounded("logger", &["-t", tag, "--", &msg], 5);
            }
        });
        Mutex::new(line)
    });
    let _ = lock(&LINES).send((tag, msg));
}

/// Sleeps for `all`, but not longer than `still` says yes.
fn sleep_while(all: Duration, still: impl Fn() -> bool) {
    let end = Instant::now() + all;
    while still() {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        std::thread::sleep(left.min(Duration::from_secs(1)));
    }
}

/// [`bounded`], with the exit code; `None`: not started, late or killed.
fn bounded_code(cmd: &str, args: &[&str], secs: u64) -> Option<i32> {
    let mut child = Command::new(cmd)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let t = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return s.code(),
            Ok(None) if t.elapsed() < Duration::from_secs(secs) => {
                std::thread::sleep(Duration::from_millis(100));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Has every unit of this name or pattern ended? False also when systemd
/// did not answer: a shell that may still run is not said to be closed, and
/// is still watched (audit K009-02).
pub(crate) fn unit_ended(unit: &str) -> bool {
    ended(bounded_code(
        "systemctl",
        &["is-active", "--quiet", unit],
        5,
    ))
}

/// `systemctl is-active`: 3 is a unit that does not run, 4 one that systemd
/// does not know (any more). Everything else may be a question gone wrong.
fn ended(code: Option<i32>) -> bool {
    matches!(code, Some(3 | 4))
}

/// Ctrl+Alt+F2 on the screen (ADR 0047, owner decision 2026-12-18): the
/// maintenance login on tty2, the way in when the screen itself is broken.
/// cage passes the key to the screen (no `-s`): its own switch would ask
/// logind as the screen's user, which logind refuses without polkit. alpd
/// asks as root (logind lets root switch). The login asks admin's password
/// there; Ctrl+Alt+F1 comes back (the kernel's own key on a text console).
fn show_maintenance_login() -> Result<Response, Fail> {
    let seat = "/org/freedesktop/login1/seat/seat0";
    let args = [
        "call",
        "org.freedesktop.login1",
        seat,
        "org.freedesktop.login1.Seat",
        "SwitchTo",
        "u",
        "2",
    ];
    if bounded("busctl", &args, 5) {
        Ok(Response::json(200, &json!({})))
    } else {
        Err(Fail::new(
            "console.tty2",
            "The maintenance login could not be shown. Restart the computer if the screen does not work.",
        ))
    }
}

/// Stable id of a hardware check (the English `item` may change).
pub fn check_id(item: &str) -> String {
    match item {
        "Processor" => "cpu".into(),
        "Memory" => "memory".into(),
        "Startup (UEFI)" => "uefi".into(),
        "Secure Boot" => "secure_boot".into(),
        "Security chip (TPM)" => "tpm".into(),
        "Storage" => "storage".into(),
        "Graphics" => "graphics".into(),
        "Wired network" => "wired_network".into(),
        other => other
            .to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join("_"),
    }
}

fn hardware_json() -> Value {
    let report_file = std::fs::read_to_string(live::REPORT_NAME_FILE)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    match live::hardware() {
        Ok((r, checks)) => {
            let word = |s: alp_hw::inspect::Status| match s {
                alp_hw::inspect::Status::Ok => "ok",
                alp_hw::inspect::Status::Note => "note",
                alp_hw::inspect::Status::Fail => "fail",
            };
            let worst = checks
                .iter()
                .map(|c| c.status)
                .max_by_key(|s| *s as u8)
                .map_or("ok", word);
            json!({
                "machine": r.machine,
                "verdict": worst,
                "checks": checks.iter().map(|c| json!({
                    "id": check_id(c.item), "code": live::check_code(c, &r), "item": c.item, "status": word(c.status), "value": c.value, "advice": c.advice
                })).collect::<Vec<_>>(),
                "report_file": report_file,
                "specs": specs_json(&r),
                "rating": rating_json(&alp_hw::rating::rate(&r)),
                "root_elsewhere": r.root_elsewhere,
                // Running from the ALP-OS stick (its ALP-REPORT drive has the
                // Windows-readable type; an installed disk's has the Linux one).
                "on_stick": r.disks.iter().any(|d| d.is_system_disk && alp_hw::inspect::is_start_stick(d)),
            })
        }
        Err(e) => {
            eprintln!("alpd: hardware check: {e}");
            json!({"machine": "", "verdict": "note", "checks": [], "report_file": report_file,
                   "specs": null})
        }
    }
}

/// `hardware.rating` (ADR 0050): the 1-10 score, its chip and the photo
/// search level, as text keys.
fn rating_json(r: &alp_hw::rating::Rating) -> Value {
    json!({
        "score": r.score,
        "label": r.label.key(),
        "search": r.search.key(),
        "not_recommended": r.not_recommended(),
    })
}

/// `hardware` until the check at start is done (usually well under a
/// second): no checks yet, nothing failed.
fn hardware_pending() -> Value {
    json!({"machine": "", "verdict": "note", "checks": [], "report_file": null,
           "specs": null, "pending": true})
}

/// "This computer" (T25): the facts of the hardware report, for display.
pub fn specs_json(r: &alp_hw::inspect::HwReport) -> Value {
    use alp_hw::DiskTransport as T;
    use alp_hw::inspect::NicKind;
    json!({
        "cpu": {"model": r.cpu.model, "threads": r.cpu.threads},
        "memory_bytes": r.ram_bytes,
        "disks": r.disks.iter().map(|d| json!({
            "name": d.id.0, "model": d.model, "size_bytes": d.size_bytes,
            "kind": match d.transport {
                T::Nvme => "nvme", T::Sata => "sata", T::Usb => "usb",
                T::Virtio => "virtio", T::Other => "other",
            },
            "internal": alp_hw::inspect::is_internal(d), "system": d.is_system_disk,
        })).collect::<Vec<_>>(),
        "graphics": r.gpus.iter().map(|g| json!({"vendor": g.vendor, "pci_id": g.pci_id}))
            .collect::<Vec<_>>(),
        "network": r.nics.iter().map(|n| json!({
            "name": n.name, "kind": if n.kind == NicKind::Wireless { "wifi" } else { "wired" },
            "driver": n.driver, "usb": n.usb, "working": n.working,
        })).collect::<Vec<_>>(),
        "tpm": r.tpm_version.map(|v| if v >= 2 { "2.0" } else { "1.2" }),
        "uefi": r.uefi,
        "secure_boot": r.secure_boot,
        "battery": alp_hw::inspect::battery(Path::new("/sys"))
            .map(|b| json!({"model": b.model, "health_percent": b.health_percent})),
    })
}

/// `system.release` (T31): the image's name and version for Settings >
/// About, from `/usr/lib/alp/release` (set for each release); `null` if
/// missing.
fn release() -> Value {
    std::fs::read_to_string("/usr/lib/alp/release")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .into()
}

/// `system.build`: "<commit> <date>" written into the image by `just
/// build-image` (`/usr/lib/alp/build`); `null` if missing.
fn build() -> Value {
    std::fs::read_to_string("/usr/lib/alp/build")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .into()
}

/// `system.battery` (T18): `null` on a desktop.
fn battery_json(sys: &Path) -> Value {
    alp_hw::inspect::battery(sys).map_or(
        Value::Null,
        |b| json!({"percent": b.percent, "charging": b.charging}),
    )
}

const UNUSABLE_ADDRESS: &str = "Your network gives this computer an address phones cannot use safely. Home addresses start with 192.168, 10, or 172.16 to 172.31: check the router, then try again.";

/// The addresses for the pairing QR: only those the certificate names.
fn qr_addresses(all: &[String]) -> Result<Vec<String>, Fail> {
    let named = alp_live::tls::named(all);
    if !named.is_empty() {
        return Ok(named);
    }
    Err(Fail::new(
        "pair.no_network",
        if all.is_empty() {
            "ALP-OS is not on your home network yet. Connect a cable or Wi-Fi first."
        } else {
            UNUSABLE_ADDRESS
        },
    ))
}

/// What a phone can be told to use: the first address the certificate
/// names (wired first), the URLs of all of them, and whether the computer
/// has addresses but none of them.
fn phone_addresses(ports: &[live::Port]) -> (Option<String>, Vec<String>, bool) {
    let all = live::addresses(ports);
    let good = alp_live::tls::named(&all);
    let urls = good.iter().map(|a| server_url(a)).collect();
    let unusable = good.is_empty() && !all.is_empty();
    (good.first().cloned(), urls, unusable)
}

/// `network.addresses` (T14): every home-network address, wired first.
fn addresses_json(ports: &[live::Port]) -> Value {
    let mut v: Vec<&live::Port> = ports.iter().filter(|p| p.address.is_some()).collect();
    v.sort_by_key(|p| p.wifi);
    v.iter()
        .filter_map(|p| {
            let a = p.address.as_deref()?;
            Some(json!({"address": a, "url": server_url(a), "port": p.name,
                        "kind": if p.wifi { "wifi" } else { "wired" }}))
        })
        .collect::<Vec<_>>()
        .into()
}

impl Live {
    pub fn new(chain: chain::Store) -> Arc<Self> {
        // No format job survives a restart (review G1).
        format::clear_stale();
        alp_live::writing::clear_stale();
        alp_live::breather::let_go_of_old();
        Arc::new(Self {
            hardware: Arc::new(Mutex::new(hardware_pending())),
            battery: Arc::new(Mutex::new(Value::Null)),
            ssid: Arc::new(Mutex::new(None)),
            chain,
            wifi_job: Mutex::new(None),
            driver_job: Mutex::new(None),
            cards: cards::Cards::new(),
            archive_job: Mutex::new(None),
            update: Mutex::new(UpdateCache::default()),
            networks: Mutex::new(Vec::new()),
            immich: Mutex::new(ImmichCache::default()),
            late: Mutex::default(),
            tries: Mutex::new(Tries::default()),
            secret_tries: Mutex::new(Tries::default()),
            join_tries: Mutex::new(Tries::default()),
            room: Mutex::default(),
            upload_pause: UploadPause::default(),
            low_percent: live::capacity_low_percent(),
            require_index: true,
            console: Mutex::new(Console::default()),
            recovery: Arc::default(),
            states: [Arc::default(), Arc::default()],
            secret_now: Arc::default(),
            pending_recovery: Mutex::new(None),
            recovery_work: Mutex::new(()),
            recovery_expired: AtomicBool::new(false),
            confirms: Mutex::new(format::Confirms::default()),
            require_reset_confirm: true,
            archive_health: Mutex::new(None),
            rec: ARCHIVE_RECOVERY,
            pwc: SYSTEM_PASSWORD_CHANGE,
            change_ask: Mutex::new(None),
            password_ok: index::check,
            wipe: reset_everything,
            format: format_disk,
            check: disks::check_disk,
            serious: index::serious,
            family: Arc::new(FamilySync::default()),
            power_job: Mutex::new(None),
            pairing: Mutex::new(pairing::Pairing::default()),
            prefs: Arc::new(Mutex::new(prefs::Prefs::load_from(Path::new(prefs::PATH)))),
            prefs_file: prefs::PATH.into(),
            clock_set: clock::set_by_person,
            clock_hand: clock::set_hand,
            display_pending: Mutex::new(None),
            mode_now: Mutex::new(None),
            randr: display::randr,
            revert_after: Duration::from_secs(15),
            net: network::Net::new(),
            panel: screen::Panel::new(),
            keyboard: keyboard::Keyboard::new(),
            speakers: speakers::Speakers::new(),
        })
    }

    /// At start: a planned restart's one-time unlock opens the index
    /// (ADR 0053); else an unprotected index opens by itself. The archive
    /// and Immich follow. Otherwise the screen asks for the password.
    pub fn auto_unlock(self: &Arc<Self>) {
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            use index::RestartTaken as Taken;
            match index::restart_unlock_at_start() {
                Taken::Opened => {
                    eprintln!(
                        "alpd: the index is open (planned restart: opened once by itself; the one-time key is removed)"
                    );
                    index_opened_at_start();
                    return;
                }
                Taken::NotYet { left } => me.disarm_later(Duration::from_secs(left)),
                Taken::NotUsed(why) => eprintln!(
                    "alpd: planned-restart unlock not used ({why}); the password opens the archive"
                ),
                Taken::Nothing => {}
            }
            match index::tpm_unlock().inspect(|_| {
                // Encrypting was cut off before cryptsetup began (ADR 0018): the
                // stick stays unprotected and can start it again.
                if let Err(e) = index::abort_unstarted_encrypt() {
                    eprintln!("alpd: encrypt: {e}");
                }
            }) {
                Ok(true) => {
                    eprintln!(
                        "alpd: the index is open ({})",
                        if index::plain() {
                            "unprotected"
                        } else {
                            "the security chip opened it"
                        }
                    );
                    index_opened_at_start();
                }
                Ok(false) => {}
                Err(e) => eprintln!("alpd: the security chip did not open the index: {e}"),
            }
        });
    }

    /// An armed one-time unlock of this boot whose restart did not come
    /// (alpd started again meanwhile): removed when its time is up.
    fn disarm_later(self: &Arc<Self>, after: Duration) {
        std::thread::spawn(move || {
            std::thread::sleep(after + Duration::from_secs(1));
            if let index::RestartTaken::NotUsed(why) = index::restart_unlock_at_start() {
                eprintln!("alpd: planned-restart unlock removed ({why})");
            }
        });
    }

    /// The scheduled restart's timer follows the setting (ADR 0053): at
    /// start and after a change of the schedule or the time zone.
    pub fn apply_reboot_schedule(&self) {
        if !self.require_index {
            return;
        }
        let p = lock(&self.prefs).clone();
        set_reboot_schedule(&p);
    }

    /// The settings, for their backup on the archive (ADR 0041).
    fn kept_settings(&self) -> KeptSettings {
        KeptSettings {
            prefs: Arc::clone(&self.prefs),
            file: self.prefs_file.clone(),
        }
    }

    /// `POST settings/earlier {password}` or `{leave: true}`: the settings
    /// an earlier system kept on this archive come back with the ALP-OS
    /// Password of then (an archive without encryption, opened by a system
    /// with another password), or the person goes on without them.
    fn settings_earlier(&self, req: &Request) -> Result<Response, Fail> {
        let not_now = |e: String| {
            eprintln!("alpd: earlier settings: {e}");
            Fail::new(
                "settings.earlier_failed",
                "The settings could not be read. Please try again.",
            )
        };
        if body(req)?.get("leave").and_then(Value::as_bool) == Some(true) {
            sysbackup::leave_earlier().map_err(not_now)?;
            return Ok(Response::json(200, &json!({})));
        }
        // Its own answer for a wrong one: this is not the sign-in's.
        let pw = password_field(req)?;
        match self
            .kept_settings()
            .with(|s| sysbackup::earlier_password(&pw, s))
        {
            Ok(true) => Ok(Response::json(200, &json!({}))),
            Ok(false) => Err(Fail::new(
                "settings.earlier_wrong",
                "This is not the password from before.",
            )),
            Err(e) => Err(not_now(e)),
        }
    }

    /// How long the console stays signed in without use ("Lock after").
    fn idle_lock(&self) -> Duration {
        Duration::from_secs(u64::from(lock(&self.prefs).idle_lock_seconds))
    }

    /// Is the console signed in for this request? First start (no password
    /// yet) counts as signed in. Touches the idle timer when `touch`.
    fn console_open(&self, req: &Request, touch: bool) -> bool {
        if !self.require_index || index::lock_state() == "setup" {
            return true;
        }
        // Level 1 (ADR 0016): no password chosen, nothing to sign in with.
        if index::configured().is_some() && index::protection() == "none" {
            return true;
        }
        let mut c = lock(&self.console);
        // Owner decision 2026-11-23 (0.2.6 report): no idle lock until the
        // setup screens are finished (or left with "Later"); a pause on a
        // setup step must not ask to sign in. The session cookie is still
        // needed, and a restart still ends the session. Bounded (security
        // review 2026-11-23): a setup left open on an unattended console
        // still locks after SETUP_IDLE without use.
        let idle = console_idle(self.idle_lock(), !archive::setup_done());
        let fresh = c.last.is_some_and(|t| t.elapsed() < idle);
        let ok = fresh
            && c.token
                .as_ref()
                .is_some_and(|t| cookie(req, COOKIE).is_some_and(|v| ct_eq(v, t)));
        if !fresh {
            c.token = None;
        }
        if ok && touch {
            c.last = Some(Instant::now());
        }
        ok
    }

    /// The hardware rating (ADR 0050), once the check at start is done.
    fn rating(&self) -> Option<u8> {
        lock(&self.hardware)["rating"]["score"]
            .as_u64()
            .and_then(|s| u8::try_from(s).ok())
    }

    /// `GET gallery/gate`: nginx asks this before it passes a gallery
    /// request on 127.0.0.1:8412 to the photo service (`auth_request`). The
    /// answer carries the family account's key for nginx to add, only while
    /// the console is signed in: locking the console closes the gallery at
    /// once, with nothing to clean up. A browser can never read the key:
    /// every browser request carries `Sec-Fetch-Site` (nginx does not pass
    /// it on), and those are refused here. 401 for every refusal.
    fn gallery_gate(&self, req: &Request, get: bool) -> Response {
        let no = || Response::json(401, &json!({}));
        if !get || req.header("sec-fetch-site").is_some() || req.header("origin").is_some() {
            return no();
        }
        if !self.console_open(req, false) {
            return no();
        }
        let Some(key) = immich::family_key() else {
            return no();
        };
        let mut r = Response::json(200, &json!({}));
        r.headers
            .push(("X-Alp-Gallery-Key", key.as_str().to_string()));
        if let Some(line) = immich::live_line_key() {
            r.headers
                .push(("X-Alp-Live-Line-Key", line.as_str().to_string()));
        }
        r
    }

    /// `DELETE gallery/trash`: the gallery's own Delete (owner, 2026-12-23).
    /// nginx sends the page's `DELETE /api/assets` here (127.0.0.1:8412
    /// only), with the console's cookie. The photos go to the photo
    /// service's trash, which keeps them 160 days and gives them back on
    /// Restore; deleting for good (`force`) is refused: only the password
    /// empties the trash. Answers in the photo service's own shape, which
    /// the page shows as it is.
    fn gallery_trash(self: &Arc<Self>, req: &Request) -> Response {
        let no = |status: u16, message: &str| {
            Response::json(status, &json!({"message": message, "statusCode": status}))
        };
        if !self.console_open(req, true) {
            return no(401, "Sign in on the screen first.");
        }
        if self.require_index && !index::is_open() {
            return no(423, "The archive is closed.");
        }
        if self.critical_now() {
            return no(
                409,
                "The backup is at risk. Fix the problem shown first; until then nothing is deleted.",
            );
        }
        let Ok(b) = body(req) else {
            return no(400, "Nothing to delete.");
        };
        if b.get("force").is_some_and(|f| f != &Value::Bool(false)) {
            return no(
                403,
                "Deleted files go to the recycle bin here. Emptying the recycle bin needs the password.",
            );
        }
        let list = b.get("ids").and_then(Value::as_array);
        let ids: Vec<String> = list
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        // All or nothing: one id that is not text refuses the whole list.
        if list.is_some_and(|l| l.len() != ids.len()) {
            return no(400, "Nothing to delete.");
        }
        if ids.is_empty() || ids.len() > 1000 {
            return no(400, "Choose 1 to 1000 photos.");
        }
        lock(&self.immich).look_again();
        match immich::trash_assets(&ids) {
            Ok(_) => Response::json(200, &json!({})),
            Err(e) => {
                eprintln!("alpd: gallery: moving to the trash failed ({})", e.key);
                no(
                    502,
                    "The files could not be moved to the recycle bin. Please try again.",
                )
            }
        }
    }

    /// A new console session; the cookie goes on `r`.
    fn sign_in(&self, r: Response) -> Response {
        self.sign_in_as(r, false)
    }

    /// [`Self::sign_in`]; `again`: the password was asked again by the
    /// session that is signed in now ([`Self::same_session`]), so the
    /// confirmations it was given stay, and so does the session itself: the
    /// gallery got its cookie once, when it was loaded (review 2026-12-25,
    /// R4). Any other sign-in, also after a lock, makes a new session.
    fn sign_in_as(&self, mut r: Response, again: bool) -> Response {
        let mut c = lock(&self.console);
        let token = match c.token.take() {
            Some(t) if again => t,
            _ => random_hex(),
        };
        r.headers.push((
            "Set-Cookie",
            format!(
                "{COOKIE}={}; Path=/api/; HttpOnly; SameSite=Strict",
                token.as_str()
            ),
        ));
        c.token = Some(token);
        c.last = Some(Instant::now());
        if !again {
            lock(&self.confirms).clear();
        }
        drop(c);
        self.card_seen();
        r
    }

    /// Wait after several wrong passwords (shared by every password check).
    fn password_wait(&self) -> Result<(), Fail> {
        let wait = lock(&self.tries).wait();
        if wait > 0 {
            return Err(wait_fail(wait));
        }
        Ok(())
    }

    /// Check the admin password (sign-in, delete, empty trash).
    /// Installs or removes a Wi-Fi driver (ADR 0042). During setup there
    /// is no password yet; afterwards the ALP-OS Password comes with the
    /// request, checked like every other change of the system.
    fn driver(self: &Arc<Self>, req: &Request, install: bool) -> Result<Response, Fail> {
        let b = body(req)?;
        let pci_id = field(&b, "pci_id")?
            .as_str()
            .ok_or_else(|| Fail::new("request.json", "\"pci_id\" must be text."))?
            .to_string();
        if index::lock_state() != "setup" {
            let pw = password_field(req)?;
            self.check_password(&pw)?;
        }
        if !install {
            // Not under a running install (its files would be pulled away).
            if Job::running(&lock(&self.driver_job)) {
                return Err(Fail::new(
                    "driver.busy",
                    "A driver is being installed. Try again when it is done.",
                ));
            }
            wifidriver::remove(&pci_id)?;
            return Ok(Response::json(200, &json!({})));
        }
        {
            let mut j = lock(&self.driver_job);
            if Job::running(&j) {
                return Err(Fail::new(
                    "driver.busy",
                    "A driver is already being installed.",
                ));
            }
            *j = Some(Job::start(
                "driver.install",
                "download",
                "Downloading the driver files…",
                None,
            ));
        }
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let set = |f: &dyn Fn(&mut Job)| {
                if let Some(j) = lock(&me.driver_job).as_mut() {
                    f(j);
                }
            };
            let say = |m: &str| set(&|j| j.message = m.to_string());
            let r = job::caught(|| wifidriver::install(&pci_id, &say));
            match r.unwrap_or_else(|| {
                Err(Fail::new(
                    "driver.failed",
                    "The driver could not be installed. Please try again.",
                ))
            }) {
                Ok(()) => set(&|j| {
                    j.state = "done";
                    j.message = "Wi-Fi works now.".into();
                }),
                Err(e) => set(&|j| {
                    j.state = "failed";
                    j.message = e.message.clone();
                    j.error = Some(e.clone());
                }),
            }
        });
        Ok(Response::json(202, &json!({})))
    }

    fn check_password(&self, pw: &str) -> Result<(), Fail> {
        self.password_wait()?;
        match (self.password_ok)(pw) {
            Ok(()) => {
                *lock(&self.tries) = Tries::default();
                // Level 1 has no password: whatever was typed must not
                // become the phones' password (review of T35).
                if index::protection() != "none" {
                    self.main_password_typed(pw);
                }
                Ok(())
            }
            Err(e) => {
                if e.key == "password.wrong" {
                    lock(&self.tries).failed();
                }
                Err(e)
            }
        }
    }

    /// [`Self::check_password`] for the restore paths (`archive/reopen-pool`):
    /// a right password does not reset the tries, so sending it with each
    /// wrong recovery code never cancels the back-off (review of the 0.3
    /// restore screens, S1). The tries reset once the archive opened.
    fn check_password_keep_tries(&self, pw: &str) -> Result<(), Fail> {
        self.password_wait()?;
        match (self.password_ok)(pw) {
            Ok(()) => {
                if index::protection() != "none" {
                    self.main_password_typed(pw);
                }
                Ok(())
            }
            Err(e) => {
                if e.key == "password.wrong" {
                    lock(&self.tries).failed();
                }
                Err(e)
            }
        }
    }

    /// The main password was typed and is right: the disk binding is made
    /// and the family account gets its own random password once Immich
    /// answers (nothing when it has it already). The typed password is not
    /// kept for the family account.
    fn main_password_typed(&self, pw: &str) {
        if !self.require_index {
            return;
        }
        // Level 3 (ADR 0016): the ALP password also reopens the disk. After an
        // unlock the archive opens a moment later: wait for it (at most 5 min).
        // ADR 0053: the restart slot, made once with the typed password, so
        // that planned restarts open the archive by themselves.
        let proof = zeroize::Zeroizing::new(pw.to_string());
        let maintenance = index::protection() != "none";
        let settings = self.kept_settings();
        std::thread::spawn(move || {
            // Never next to a running password change (ADR 0054).
            let _change = lock(&PASSWORD_CHANGE);
            // A password change a power cut left is settled by the
            // password just typed (it wins); the disks and the folder
            // archive's password file then follow it (below).
            match index::password_change_settle(&proof) {
                Ok(Some(done)) => {
                    eprintln!("alpd: an interrupted password change was settled ({done:?})");
                    archive::password_changed();
                    pool::password_changed();
                }
                Ok(None) => {}
                Err(e) => eprintln!("alpd: an interrupted password change is not settled: {e}"),
            }
            // Typed just before a change that ran meanwhile: an old password
            // is written nowhere again.
            if index::check(&proof).is_err() {
                return;
            }
            // The maintenance login follows every right typed password, so
            // a change cut before it (or a failed mkpasswd) heals here.
            if maintenance && let Err(e) = admin::set_password(&proof) {
                eprintln!("alpd: maintenance login not set: {e}");
            }
            if let Err(e) = index::change_key_ensure(&proof) {
                eprintln!("alpd: password change key not prepared: {e}");
            }
            match index::restart_key_ensure(&proof) {
                Ok(true) => {
                    eprintln!("alpd: planned restarts can open the archive by themselves now")
                }
                Ok(false) => {}
                Err(e) => eprintln!("alpd: planned-restart unlock not prepared: {e}"),
            }
            drop(_change);
            // The archive opens a moment after an unlock: wait for it.
            let t = Instant::now();
            while !archive::is_open() && t.elapsed() < Duration::from_secs(300) {
                std::thread::sleep(Duration::from_secs(5));
            }
            // Both check that the password still opens the index, so a
            // late run never brings back a changed password (ADR 0054).
            if let Err(e) = archive::bind_password_if_current(&proof) {
                eprintln!("alpd: password reopening not set: {e}");
            }
            // ADR 0041: the password's key slot on every disk of an
            // encrypted pool (archives made before 0.3 get it here).
            if let Err(e) = pool::password_sync(&proof, false) {
                eprintln!("alpd: password key on the archive disks not set: {e}");
            }
            settings.password_typed(&proof);
        });
        self.start_family_worker();
    }

    /// Give the family account its password in the background, once
    /// the photo service answers. A refused try is tried again every
    /// [`FAMILY_RETRY`] (0.2.89 real-computer test: one early refusal left
    /// the gallery "still starting" for good, because nothing tried again).
    fn start_family_worker(&self) {
        if immich::family_ready() {
            return;
        }
        {
            // Under the lock: the worker clears `pending` and ends under it
            // too, so a request is never left without a worker to take it.
            let mut pending = lock(&self.family.pending);
            *pending = true;
            if self.family.worker.swap(true, Ordering::SeqCst) {
                return;
            }
        }
        let fam = Arc::clone(&self.family);
        std::thread::spawn(move || {
            let t = Instant::now();
            let mut tries = 0u32;
            while t.elapsed() < Duration::from_secs(45 * 60) && index::is_open() {
                if !*lock(&fam.pending) {
                    break;
                }
                // Not while the gallery is being put back (ADR 0025): the
                // family account comes back with it.
                if immich::ping() && !immich_restore::pending() {
                    tries += 1;
                    match fam.apply() {
                        Ok(()) => {
                            *lock(&fam.pending) = false;
                            *lock(&fam.last_error) = None;
                            eprintln!("alpd: the family account is ready: phones can sign in");
                            break;
                        }
                        Err(e) => {
                            eprintln!(
                                "alpd: family account not ready yet (try {tries}): {}",
                                e.message
                            );
                            *lock(&fam.last_error) = Some(e.message.clone());
                            std::thread::sleep(FAMILY_RETRY);
                            continue;
                        }
                    }
                }
                std::thread::sleep(Duration::from_secs(10));
            }
            let mut pending = lock(&fam.pending);
            *pending = false;
            fam.worker.store(false, Ordering::SeqCst);
        });
    }

    /// Use of the console without a request (typing in the maintenance
    /// terminal): its idle timer starts again, only while still signed in.
    fn console_in_use(&self) {
        let fresh = self.console_fresh();
        let mut c = lock(&self.console);
        if fresh && c.token.is_some() {
            c.last = Some(Instant::now());
        }
    }

    /// Signed in now, without a request (the Terminal's watcher). Uses the
    /// same "Lock after" time as the console, so both lock together.
    fn console_fresh(&self) -> bool {
        let c = lock(&self.console);
        let idle = self.idle_lock();
        c.token.is_some() && c.last.is_some_and(|t| t.elapsed() < idle)
    }

    /// The password every remote-access change that opens the archive to the
    /// internet needs (and no change at all without one being set).
    fn tunnel_password(&self, req: &Request) -> Result<(), Fail> {
        if self.require_index && (index::lock_state() == "setup" || index::protection() == "none") {
            return Err(Fail::new(
                "tunnel.no_password",
                "Choose an ALP-OS Password first to reach your archive away from home.",
            ));
        }
        let pw = password_field(req)?;
        self.check_password(&pw)
    }

    /// `POST tunnel/check {relay, password}`: "Check Relay". Is the address
    /// an ALPArchive relay that answers (see `live_tunnel::check_relay`)?
    /// Needs the password like the switch does. Nothing is saved; a relay
    /// that passed is remembered for 15 minutes, and `POST tunnel` refuses
    /// to turn remote access on (or change the relay) for any other.
    fn tunnel_check(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        self.tunnel_password(req)?;
        let r = field(&b, "relay")?
            .as_str()
            .ok_or_else(|| Fail::new("tunnel.relay", "The relay address must be text."))?
            .trim()
            .to_string();
        live_tunnel::check_relay(&r)?;
        Ok(Response::json(200, &json!({"relay": r, "ok": true})))
    }

    /// `POST tunnel {on, relay?, password?}` (ADR 0033, feature `tunnel`): the
    /// switch "Reach my archive away from home" and the family's own relay
    /// (`""`: ours). Turning it on starts `alp-tunnel.service`; off stops it.
    /// Every call with `on: true` needs the ALP password (review should-fix
    /// 3): it opens the archive to the internet, as the Terminal opens a shell.
    /// So does every relay change, on or off: the relay is signed into what
    /// paired phones trust (the setup phone step offers it under Advanced).
    fn tunnel_set(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let relay_change = b.get("relay").is_some_and(|r| !r.is_null());
        if b["on"].as_bool() == Some(true) || relay_change {
            self.tunnel_password(req)?;
        }
        if self.require_index && !index::is_open() {
            return Err(Fail::new(
                "tunnel.not_ready",
                "Unlock ALP-OS first; remote access keeps its key there.",
            ));
        }
        let on = field(&b, "on")?
            .as_bool()
            .ok_or_else(|| Fail::new("request.invalid", "\"on\" must be true or false."))?;
        let mut new_relay: Option<String> = None;
        if let Some(r) = b.get("relay").filter(|r| !r.is_null()) {
            let r = r
                .as_str()
                .ok_or_else(|| Fail::new("tunnel.relay", "The relay address must be text."))?;
            let r = r.trim();
            // Only a relay that passed "Check Relay" is kept or used.
            if !r.is_empty() && !live_tunnel::was_checked(r) {
                return Err(Fail::new(
                    "tunnel.not_checked",
                    "Check the relay address first.",
                ));
            }
            live_tunnel::set_relay(r, &live::addresses(&live::ports()))?;
            new_relay = Some(r.to_string());
        }
        if on && live_tunnel::relay().is_none() {
            return Err(live_tunnel::no_relay());
        }
        let write = lock(&PREFS_WRITE);
        let mut next = lock(&self.prefs).clone();
        next.remote_access = on;
        if let Some(r) = new_relay {
            next.remote_relay = r;
        }
        if self.require_index {
            archive::state_ready().map_err(|e| {
                Fail::new(
                    "state.not_ready",
                    format!("The setting was not saved: {e}."),
                )
            })?;
        }
        next.save_to(&self.prefs_file).map_err(|e| {
            eprintln!("alpd: prefs not saved: {e}");
            Fail::new("internal", "The setting was not saved. Please try again.")
        })?;
        *lock(&self.prefs) = next;
        drop(write);
        if on {
            // A new relay reaches a running tunnel through a restart.
            live_tunnel::start()?;
        } else {
            live_tunnel::stop();
        }
        Ok(Response::json(
            200,
            &json!({"tunnel": live_tunnel::state_json(on, false, index::is_open(), &lock(&self.prefs).remote_relay)}),
        ))
    }

    /// Background: remote access follows the switch and the index (on
    /// only while both are), every 10 s.
    pub fn watch_tunnel(self: &Arc<Self>) {
        if !live_tunnel::available() {
            return;
        }
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(10));
                let on = lock(&me.prefs).remote_access;
                live_tunnel::reconcile(on, index::is_open());
            }
        });
    }

    /// `POST terminal/start {password}` (docs/plans/live-terminal.md, T5):
    /// behind the console sign-in like every route, and the password again
    /// each time, in the same counter and back-off as sign-in. Not without
    /// a password (protection level 1 or setup): there is nothing to check.
    fn terminal_start(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        if self.require_index && (index::lock_state() == "setup" || index::protection() == "none") {
            return Err(Fail::new(
                "terminal.no_password",
                "Choose an ALP-OS Password first to use the Terminal.",
            ));
        }
        let pw = password_field(req)?;
        self.check_password(&pw)?;
        let me = Arc::clone(self);
        let url = live_terminal::start(move || me.console_fresh())?;
        Ok(Response::json(200, &json!({"url": url})))
    }

    /// `POST admin-shell/start {password, pts}` (ADR 0043, ADR 0047): the
    /// maintenance terminal, an `admin` shell with sudo on the pty `pts` of
    /// the screen's terminal window. Off without an ALP-OS Password (owner
    /// decision); the password again each time, in the same counter and
    /// back-off as sign-in.
    fn admin_shell_start(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        if self.require_index && (index::lock_state() == "setup" || index::protection() == "none") {
            return Err(Fail::new(
                "admin_shell.no_password",
                "The maintenance terminal needs an ALP-OS Password. Choose one first.",
            ));
        }
        let pts = pts_field(req)?;
        let pw = password_field(req)?;
        self.check_password(&pw)?;
        if !live_admin_shell::available() {
            return Err(Fail::new(
                "admin_shell.unavailable",
                "This system has no maintenance terminal.",
            ));
        }
        // sudo checks the admin password file: make it match the ALP-OS
        // Password just checked (it may be missing or older; review N4).
        if self.require_index
            && let Err(e) = admin::set_password(&pw)
        {
            eprintln!("alpd: admin shell: sudo password not refreshed: {e}");
        }
        // The other way round it is the same: it closes for the terminal.
        let _shut = secret::keep_shut();
        if self.require_index
            && let Err(e) = secret::shut()
        {
            eprintln!("alpd: admin shell: not opened: {e}");
            return Err(Fail::new(
                "secret.busy",
                "The Secret folder is still in use. Wait until it is closed, then try again.",
            ));
        }
        let (a, b, c) = (Arc::clone(self), Arc::clone(self), Arc::clone(self));
        live_admin_shell::start(
            live_admin_shell::Console {
                signed_in: Box::new(move || a.console_fresh()),
                in_use: Box::new(move || b.console_in_use()),
                lock_after: Box::new(move || c.idle_lock()),
            },
            pts,
        )?;
        Ok(Response::json(200, &json!({})))
    }

    /// `POST user-shell/start {password, pts}` (ADR 0047): Settings >
    /// Advanced > Terminal on the native screen, a shell as the limited
    /// user on the pty `pts` of the screen's terminal window, only while
    /// the archive is open (its home is there). The password each time, as
    /// for the Terminal.
    fn user_shell_start(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        if self.require_index && (index::lock_state() == "setup" || index::protection() == "none") {
            return Err(Fail::new(
                "user_shell.no_password",
                "Choose an ALP-OS Password first to use the Terminal.",
            ));
        }
        let pts = pts_field(req)?;
        let pw = password_field(req)?;
        self.check_password(&pw)?;
        let me = Arc::clone(self);
        live_user_shell::start(pts, move || me.console_fresh())?;
        Ok(Response::json(200, &json!({})))
    }

    /// `POST file-manager/start {change?, password?}` (ADR 0085): all disks
    /// in GNOME's Files, look-only; `change` lists the disks that may be
    /// changed, and needs the password each time.
    fn file_manager_start(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let change = change_list(&body(req)?["change"])?;
        // Its folders would come back while something else closes it.
        if self.archive_busy() {
            return Err(Fail::new("archive.busy", "The archive is busy."));
        }
        if !change.is_empty() {
            if self.require_index
                && (index::lock_state() == "setup" || index::protection() == "none")
            {
                return Err(Fail::new(
                    "fileman.no_password",
                    "Choose an ALP-OS Password first to change files on a disk.",
                ));
            }
            self.check_password(&password_field(req)?)?;
        }
        let (a, b, c) = (Arc::clone(self), Arc::clone(self), Arc::clone(self));
        live_fileman::start(
            &change,
            lock(&self.prefs).ui_dark,
            live_admin_shell::Console {
                signed_in: Box::new(move || a.console_fresh()),
                in_use: Box::new(move || b.console_in_use()),
                lock_after: Box::new(move || c.idle_lock()),
            },
        )?;
        Ok(Response::json(200, &json!({})))
    }

    /// `POST console/signin`: every password the native screen asks for
    /// comes here (its lock screen and its password questions; the web
    /// console's questions too).
    /// - Index still locked (after a restart): open it, as `unlock` does
    ///   (owner report 0.2.92: the photo disk stayed locked after every
    ///   restart. Only `unlock` opened the index and the archive, and the
    ///   native screen never sends it; this only checked the password).
    /// - Asked again by the session that is signed in now: that session
    ///   keeps its format confirmation (owner report 0.2.92: formatting
    ///   went back to the name page after the slide, every time, because
    ///   the password question in between cleared the confirmation).
    /// - Never while "Encrypt later" runs (the index is unmounted while it
    ///   is re-encrypted): then only the password is checked, as before.
    /// - When the index does not open for another reason than the password
    ///   (a damaged index, ...), the console still opens with a password
    ///   check, so Settings, the report and Delete everything stay
    ///   reachable; the archive stays locked (review 2026-12-17).
    fn signin(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let unlocks = signin_unlocks(self.require_index, index::lock_state(), index::encrypting());
        let unlock = || self.unlock(req);
        self.signin_then(
            req,
            unlocks.then_some(&unlock as &dyn Fn() -> Result<Response, Fail>),
        )
    }

    /// [`Self::signin`] with the index opening `unlock` (None: only the
    /// password check); separate so the fallback is tested without a stick.
    fn signin_then(
        &self,
        req: &Request,
        unlock: Option<&dyn Fn() -> Result<Response, Fail>>,
    ) -> Result<Response, Fail> {
        if let Some(unlock) = unlock {
            match unlock() {
                Ok(r) => return Ok(r),
                Err(e) if !signin_falls_back(e.key) => return Err(e),
                // Only the key and alpd's own words; never the password.
                Err(e) => eprintln!(
                    "alpd: sign-in: the index did not open ({}); the console opens without it",
                    e.key
                ),
            }
        }
        let pw = password_field(req)?;
        let again = self.same_session(req);
        self.check_password(&pw)?;
        Ok(self.sign_in_as(Response::json(200, &json!({})), again))
    }

    /// Does `req` carry the console session that is signed in now (its
    /// cookie, not idle)? Only reads: nothing is touched or ended.
    fn same_session(&self, req: &Request) -> bool {
        let c = lock(&self.console);
        let idle = console_idle(self.idle_lock(), !archive::setup_done());
        c.last.is_some_and(|t| t.elapsed() < idle)
            && c.token
                .as_ref()
                .is_some_and(|t| cookie(req, COOKIE).is_some_and(|v| ct_eq(v, t)))
    }

    /// The three positions of a password change: the same until a change
    /// succeeds or they go unused for [`CHANGE_POSITIONS_FOR`] (ADR 0054).
    fn change_positions(&self) -> Result<[usize; 3], Fail> {
        let mut ask = lock(&self.change_ask);
        let pos = match *ask {
            Some((t, p)) if t.elapsed() < CHANGE_POSITIONS_FOR => p,
            _ => recovery_positions()?,
        };
        *ask = Some((Instant::now(), pos));
        Ok(pos)
    }

    fn change_mode(&self) -> Result<index::ChangeMode, Fail> {
        let mode = (self.pwc.mode)(self.has_recovery())?;
        if mode == index::ChangeMode::NoPassword {
            return Err(Fail::new(
                "password.change_none",
                "This ALP-OS has no password to change.",
            ));
        }
        Ok(mode)
    }

    /// `GET password/change` (ADR 0054): what a change asks for. `mode`:
    /// `words` (the three `positions`), `words_all` (all `words`, with the
    /// extra passphrase when `passphrase`; or the current password) or
    /// `password` (the current password).
    fn password_change_ask(&self) -> Result<Response, Fail> {
        let mode = self.change_mode()?;
        let mut v = json!({
            "mode": mode.name(),
            "words": recovery::WORDS,
            "passphrase": mode == index::ChangeMode::WordsAll && (self.serious)(),
        });
        if mode == index::ChangeMode::Words {
            v["positions"] = json!(self.change_positions()?);
        }
        Ok(Response::json(200, &v))
    }

    /// `POST password/change {words | password, passphrase, new_password,
    /// confirm}` (ADR 0054): the words (or the current password) are
    /// checked with the back-off shared by every password check, then the
    /// new password replaces the old one everywhere.
    fn password_change(&self, req: &Request) -> Result<Response, Fail> {
        use index::ChangeMode;
        let mut b = body(req)?;
        let text = |b: &mut Value, k: &str| -> zeroize::Zeroizing<String> {
            let v = b.as_object_mut().and_then(|o| o.remove(k));
            let s = match v {
                Some(Value::String(mut s)) => {
                    let out = s.clone();
                    zeroize::Zeroize::zeroize(&mut s);
                    out
                }
                _ => String::new(),
            };
            zeroize::Zeroizing::new(s)
        };
        let new = text(&mut b, "new_password");
        let confirm = text(&mut b, "confirm");
        let current = text(&mut b, "password");
        let passphrase = text(&mut b, "passphrase");
        let mut typed: Vec<(usize, zeroize::Zeroizing<String>)> = Vec::new();
        if let Some(Value::Object(m)) = b.as_object_mut().and_then(|o| o.remove("words")) {
            for (k, v) in m {
                if let (Ok(pos), Value::String(mut w)) = (k.parse::<usize>(), v) {
                    typed.push((pos, zeroize::Zeroizing::new(w.clone())));
                    zeroize::Zeroize::zeroize(&mut w);
                }
            }
        }
        if new.is_empty() {
            return Err(Fail::new(
                "request.json",
                "The request misses \"new_password\".",
            ));
        }
        if !ct_eq(&new, &confirm) {
            return Err(Fail::new(
                "password.mismatch",
                "The two new passwords are not the same.",
            ));
        }
        index::check_password(&new)?;
        self.password_wait()?;
        let mode = self.change_mode()?;
        let words_wrong = || {
            lock(&self.tries).failed();
            Fail::new(
                "password.words_wrong",
                "These words are not right. Please check them against your paper.",
            )
        };
        let proven_by_password = match mode {
            ChangeMode::NoPassword => unreachable!("refused by change_mode"),
            ChangeMode::Password => true,
            ChangeMode::WordsAll => !current.is_empty(),
            ChangeMode::Words => {
                let Some((_, ask)) = *lock(&self.change_ask) else {
                    return Err(Fail::new(
                        "password.change_again",
                        "Please open this page again.",
                    ));
                };
                let pairs: Vec<(usize, &str)> = ask
                    .iter()
                    .map(|&p| {
                        let w = typed
                            .iter()
                            .find(|(q, _)| *q == p)
                            .map_or("", |(_, w)| w.as_str());
                        (p, w)
                    })
                    .collect();
                // The wait, the check and a wrong try under one lock, so
                // parallel answers cannot slip past the back-off.
                let mut tries = lock(&self.tries);
                let wait = tries.wait();
                if wait > 0 {
                    return Err(wait_fail(wait));
                }
                if !(self.pwc.words)(&pairs) {
                    tries.failed();
                    return Err(Fail::new(
                        "password.words_wrong",
                        "These words are not right. Please check them against your paper.",
                    ));
                }
                false
            }
        };
        if proven_by_password {
            if current.is_empty() {
                return Err(Fail::new(
                    "request.json",
                    "The request misses \"password\".",
                ));
            }
            // Not `check_password`: its after-sign-in work (disk slots, the
            // folder archive's password file) would run with the old
            // password while the new one is applied (ADR 0054).
            if let Err(e) = (self.password_ok)(&current) {
                if e.key == "password.wrong" {
                    lock(&self.tries).failed();
                }
                return Err(e);
            }
        } else if mode == ChangeMode::WordsAll {
            typed.sort_by_key(|(p, _)| *p);
            let all = zeroize::Zeroizing::new(
                typed
                    .iter()
                    .map(|(_, w)| w.trim())
                    .collect::<Vec<_>>()
                    .join(" "),
            );
            let secret = match recovery_input(&all, &passphrase) {
                Ok(RecoveryInput::Secret(s)) => s,
                Ok(_) => return Err(words_wrong()),
                Err(e) if e.key == "recovery.word_unknown" || e.key == "recovery.checksum" => {
                    lock(&self.tries).failed();
                    return Err(e);
                }
                Err(e) => return Err(e),
            };
            if !(self.pwc.all)(&secret).map_err(|e| recovery_fail(&e))? {
                return Err(words_wrong());
            }
        }
        let current = proven_by_password.then_some(current.as_str());
        (self.pwc.apply)(&new, current)?;
        if self.require_index {
            let settings = self.kept_settings();
            std::thread::spawn(move || settings.password_typed(&new));
        }
        *lock(&self.tries) = Tries::default();
        *lock(&self.change_ask) = None;
        Ok(Response::json(200, &json!({})))
    }

    /// `POST recovery/create {password, replace, passphrase}`: a new
    /// 12-word recovery code (ADR 0013), shown once. Two steps (T42,
    /// security review 2026-11-01): this binds it to the archive only as a
    /// pending config; the current code keeps working until
    /// `recovery/commit` checks three of the words. The ALP password is
    /// checked here (a wrong one counts in the back-off); an existing code
    /// is replaced only with `replace: true`. With serious encryption the
    /// extra passphrase is required.
    fn recovery_create(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        if self.require_index && !archive::is_open() {
            return Err(not_open());
        }
        let pw = password_field(req)?;
        let start = Instant::now();
        self.check_password(&pw)?;
        let checked = start.elapsed();
        let passphrase = zeroize::Zeroizing::new(
            b.get("passphrase")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        );
        if (self.serious)() {
            recovery::check_passphrase(&passphrase)?;
        } else if !passphrase.is_empty() {
            return Err(Fail::new(
                "recovery.passphrase",
                "An extra passphrase is only used when Encryption is turned on.",
            ));
        }
        let replace = b.get("replace").and_then(Value::as_bool) == Some(true);
        let _work = lock(&self.recovery_work);
        if !replace && (self.rec.has)() {
            return Err(Fail::new(
                "recovery.exists",
                "This archive has recovery words already. Replacing them makes the old words stop working.",
            ));
        }
        self.recovery_expired.store(false, Ordering::SeqCst);
        // A code shown earlier and never confirmed is forgotten first.
        if lock(&self.pending_recovery).take().is_some() {
            (self.rec.cancel)();
        }
        let replaces = (self.rec.has)();
        let code = recovery::generate()?;
        let secret = code.unlock_secret(&passphrase);
        (self.rec.bind)(&secret).map_err(|e| recovery_fail(&e))?;
        // How long the owner waited, and for what (0.2.95: about 5 minutes).
        eprintln!(
            "alpd: recovery code made: password check {} s, saving it {} s",
            checked.as_secs(),
            (start.elapsed() - checked).as_secs()
        );
        let ask = recovery_positions()?;
        *lock(&self.pending_recovery) = Some(PendingRecovery {
            made: Instant::now(),
            asked: start,
            words: zeroize::Zeroizing::new(code.words().to_vec()),
            ask,
            tries: 0,
            confirmed: false,
            replaces,
        });
        let phrase = code.phrase();
        let qr_text = code.qr_text();
        Ok(Response::json(
            200,
            &json!({"words": code.words(), "recovery_key": phrase.as_str(),
                    "qr_text": qr_text.as_str(), "qr_svg": qr::svg(&qr_text),
                    "check": ask, "expires_seconds": RECOVERY_PENDING_FOR.as_secs()}),
        ))
    }

    /// `POST install/prepare {protection, password}` (setup v3, ADR 0034):
    /// once this boot's install finished, prepare the installed disks'
    /// archive from the stick. `password` (encrypted index and pool, with
    /// the recovery words), `console` (a password for the system; files open) or
    /// `none` (no password; files open). Only while the stick itself has
    /// no password (its index would use the same names).
    fn install_prepare(&self, req: &Request) -> Result<Response, Fail> {
        let mut b = body(req)?;
        // The password out of the parsed body first; wiped below before
        // any answer, refusals included.
        let mut given = b.as_object_mut().and_then(|o| o.remove("password"));
        let protection = match b.get("protection").and_then(Value::as_str) {
            Some("password") => Ok("password"),
            Some("console") => Ok("console"),
            Some("none") => Ok("none"),
            _ => Err(Fail::new(
                "request.json",
                "\"protection\" must be password, console or none.",
            )),
        };
        let pw = match (&given, protection.as_ref().ok().copied()) {
            (_, None) => Ok(String::new()),
            (None | Some(Value::Null), Some("none")) => Ok(String::new()),
            (Some(Value::String(p)), Some("none")) if p.is_empty() => Ok(String::new()),
            (Some(Value::String(_)), Some("none")) => Err(Fail::new(
                "request.json",
                "No password goes with \"protection\": \"none\".",
            )),
            (Some(Value::String(p)), Some(_)) => Ok(p.clone()),
            _ => Err(Fail::new(
                "request.json",
                "The request misses \"password\".",
            )),
        };
        if let Some(Value::String(s)) = given.as_mut() {
            zeroize::Zeroize::zeroize(s);
        }
        let protection = protection?;
        let pw = zeroize::Zeroizing::new(pw?);
        let disk = live_install::installed_disk()
            .ok_or_else(|| Fail::new("install.not_ready", "Install ALP-OS on a disk first."))?;
        if protection != "none" {
            index::check_password(&pw)?;
        }
        let code = if protection == "password" {
            Some((recovery::generate()?, recovery_positions()?))
        } else {
            None
        };
        live_target::begin(disk, protection, pw, code)?;
        Ok(Response::json(
            202,
            &json!({"install": live_install::state_json()}),
        ))
    }

    /// One of [`INSTALL_TARGET`], after [`Self::need_stick_setup`].
    fn install_target(&self, path: &str, req: &Request) -> Result<Response, Fail> {
        match path {
            "install/prepare" => self.install_prepare(req),
            "install/words" => body(req).and_then(|_| install_words()),
            "install/words/commit" => self.install_words_commit(req),
            _ => body(req)
                .and_then(|_| live_target::finish())
                .map(|()| Response::json(200, &json!({}))),
        }
    }

    /// `POST install/words/commit {words: {"<position>": "<word>", …}}`:
    /// the three words asked for are typed back; then the new code stays.
    /// After too many wrong tries new words replace them (show them again).
    fn install_words_commit(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        refuse_skip_check(&b)?;
        let typed = b
            .get("words")
            .and_then(Value::as_object)
            .ok_or_else(|| Fail::new("request.json", "\"words\" must be an object."))?
            .clone();
        let right = live_target::words(|code, ask| {
            ask.iter().fold(true, |ok, &i| {
                let w = typed
                    .get(&i.to_string())
                    .and_then(Value::as_str)
                    .map(|w| w.trim().to_lowercase())
                    .unwrap_or_default();
                ct_eq(&w, &code.words()[i - 1]) & ok
            })
        })?;
        match live_target::check(right, RECOVERY_COMMIT_TRIES, || {
            Ok((recovery::generate()?, recovery_positions()?))
        })? {
            live_target::Checked::Right => Ok(Response::json(200, &json!({}))),
            live_target::Checked::Wrong => Err(Fail::new(
                "recovery.commit_wrong",
                "One of the words does not match. Please check them against what you wrote down.",
            )),
            live_target::Checked::Replaced => Err(Fail::new(
                "recovery.commit_gone",
                "Too many wrong words, so new words were made. Please write down the new words.",
            )),
        }
    }

    /// `POST recovery/commit {words: {"<position>": "<word>", …}}` (T42):
    /// the three words asked for by `recovery/create` are typed back; then
    /// the new code replaces the old one. Wrong words keep the old code;
    /// after a few tries, or 30 minutes, the new code is thrown away.
    fn recovery_commit(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        refuse_skip_check(&b)?;
        let typed = b
            .get("words")
            .and_then(Value::as_object)
            .ok_or_else(|| Fail::new("request.json", "\"words\" must be an object."))?;
        let _work = lock(&self.recovery_work);
        let mut pending = lock(&self.pending_recovery);
        let Some(p) = pending.as_mut() else {
            if self.recovery_expired.swap(false, Ordering::SeqCst) {
                return Err(recovery_expired());
            }
            return Err(Fail::new(
                "recovery.no_pending",
                "No new recovery words are waiting. Your current words still work.",
            ));
        };
        if p.made.elapsed() > RECOVERY_PENDING_FOR && !p.confirmed {
            *pending = None;
            drop(pending);
            (self.rec.cancel)();
            return Err(recovery_expired());
        }
        let right = p.ask.iter().fold(true, |ok, &i| {
            let w = typed
                .get(&i.to_string())
                .and_then(Value::as_str)
                .map(|w| w.trim().to_lowercase())
                .unwrap_or_default();
            ct_eq(&w, &p.words[i - 1]) & ok
        });
        if !right && !p.confirmed {
            p.tries += 1;
            if p.tries >= RECOVERY_COMMIT_TRIES {
                let replaces = p.replaces;
                *pending = None;
                drop(pending);
                (self.rec.cancel)();
                return Err(Fail::new(
                    "recovery.commit_gone",
                    if replaces {
                        "Too many wrong words, so the new words were thrown away. Your current words still work; you can make new ones."
                    } else {
                        "Too many wrong words. Please make new recovery words."
                    },
                ));
            }
            return Err(Fail::new(
                "recovery.commit_wrong",
                "One of the words does not match. Please check them against what you wrote down.",
            ));
        }
        let (words, replaces, again) = (p.words.clone(), p.replaces, p.confirmed);
        // Nobody else changes it now: that takes `recovery_work` first.
        drop(pending);
        // The words' check (ADR 0054) goes first and comes back for the new
        // words, so it never belongs to words that no longer open.
        (self.rec.check_drop)().map_err(|e| recovery_fail(&e))?;
        let done = (self.rec.commit)();
        if let Err(e) = &done
            && e != recovery::OLD_LEFT
        {
            return Err(recovery_fail(e));
        }
        if let Err(e) = (self.rec.check_write)(&words) {
            // Without it a password change asks for all the words.
            eprintln!("alpd: the words' check was not kept: {e}");
        }
        if let Some(p) = lock(&self.pending_recovery).as_mut() {
            p.confirmed = true;
        }
        self.recovery.forget();
        if !again && replaces {
            // The date only, never the words (the (i) log reads the journal).
            eprintln!("alpd: recovery code replaced");
            // In the event log too, so the owner sees when the words changed
            // (security review 2026-12-05, recovery-words replace).
            events::record(events::Event {
                at: events::now(),
                kind: "recovery.replace",
                disk: String::new(),
                size_bytes: 0,
                mode: None,
                fs: None,
                result: "done",
                code: None,
            });
        }
        // The old code is not removed yet: kept waiting, so that asking
        // again finishes it.
        done.map_err(|e| recovery_fail(&e))?;
        *lock(&self.pending_recovery) = None;
        Ok(Response::json(200, &json!({})))
    }

    /// `POST recovery/cancel`: forget a new code that was not confirmed.
    fn recovery_cancel(&self) -> Response {
        let _work = lock(&self.recovery_work);
        let was = lock(&self.pending_recovery).take();
        if was.is_some() {
            (self.rec.cancel)();
        }
        Response::json(200, &json!({}))
    }

    /// The same when the screen is locked, which must not wait for the
    /// disks: a code being made or kept now is looked at when that is done.
    fn recovery_locked(self: &Arc<Self>) {
        let me = Arc::clone(self);
        let locked = Instant::now();
        // The words are gone from memory at once where nothing runs.
        let forget = move || {
            let _work = lock(&me.recovery_work);
            let mut p = lock(&me.pending_recovery);
            // One made after the next sign-in is not touched.
            if p.as_ref().is_some_and(|p| p.asked <= locked) {
                *p = None;
                drop(p);
                (me.rec.cancel)();
            }
        };
        if self.recovery_work.try_lock().is_ok() {
            forget();
        } else {
            std::thread::spawn(forget);
        }
    }

    /// A pending code older than its time is thrown away (checked on every
    /// state poll; not while one is being made or kept).
    fn expire_pending_recovery(&self) {
        let Ok(_work) = self.recovery_work.try_lock() else {
            return;
        };
        let mut p = lock(&self.pending_recovery);
        if p.as_ref()
            .is_some_and(|p| p.made.elapsed() > RECOVERY_PENDING_FOR)
            && !p.take().is_some_and(|p| p.confirmed)
        {
            drop(p);
            (self.rec.cancel)();
            self.recovery_expired.store(true, Ordering::SeqCst);
        }
    }

    /// `POST archive/encrypt` (ADR 0018, T41): only goes on with a run that
    /// was cut off. New runs are refused (owner 2026-12-12, ADR 0036).
    fn archive_encrypt(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        // A run that stopped (power cut, a failure) can be started again.
        if !encrypt_goes_on(index::encrypt_step().as_deref(), index::plain()) {
            return Err(Fail::new(
                "encrypt.off",
                "Encrypting an archive that already has photos comes in a later version. Nothing was changed.",
            ));
        }
        self.need_open()?;
        let b = body(req)?;
        let pw = zeroize::Zeroizing::new(
            field(&b, "password")?
                .as_str()
                .ok_or_else(|| Fail::new("request.json", "\"password\" must be text."))?
                .to_string(),
        );
        if archive::record().is_none() {
            return Err(not_open());
        }
        self.check_password(&pw)?;
        if Job::running(&lock(&self.archive_job)) || Self::copying() {
            return Err(Fail::new("archive.busy", "The archive is busy."));
        }
        let job = self.start_encrypt(pw);
        Ok(Response::json(202, &json!({"job": job})))
    }

    /// The encrypt-later job (ADR 0018); also resumes after a power cut.
    fn start_encrypt(self: &Arc<Self>, pw: zeroize::Zeroizing<String>) -> Value {
        let job = Job::start(
            "archive.encrypt",
            "stopping",
            "Stopping the photo service…",
            Some(0),
        );
        let answer = job.json();
        {
            // Check and take the job slot under one lock (two requests at once).
            let mut slot = lock(&self.archive_job);
            if Job::running(&slot) {
                return slot.as_ref().map_or(Value::Null, Job::json);
            }
            *slot = Some(job);
        }
        index::set_encrypting(true);
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let res = me.drive("archive.encrypt", |say| {
                let failed = |e: String| job::End::failed(archive::CODE_ENCRYPT, "encrypting", e);
                // Only a run that has not begun can still be refused.
                if index::encrypt_step().is_none() {
                    archive::encrypt_precheck().map_err(failed)?;
                }
                index::set_encrypt_step(Some("index")).map_err(failed)?;
                systemctl(&["stop", immich::UNIT]);
                // The unpack holds the index (its home bind) and must not
                // write while the stick is encrypted; Immich's start below
                // brings it back (alp-immich.service wants it).
                systemctl(&["stop", immich::IMAGES_UNIT]);
                systemctl(&["stop", "nginx.service"]);
                say(&job::Update::step("encrypting", "Locking the stick with your password…", 10));
                index::encrypt_in_place(&pw, &mut |m| say(&job::Update::step("encrypting", m, 15)))
                    .map_err(failed)?;
                index::set_encrypt_step(Some("archive")).map_err(failed)?;
                if let Err(e) = admin::set_password(&pw) {
                    eprintln!("alpd: maintenance login not set: {e}");
                }
                archive::encrypt_archive(&pw, say).map_err(failed)?;
                index::set_encrypt_step(Some("cleanup")).map_err(failed)?;
                say(&job::Update::step("starting", "Starting the photo service on the encrypted archive…", 96));
                systemctl(&["start", immich::UNIT]);
                let t = Instant::now();
                while !immich::ping() && t.elapsed() < Duration::from_secs(15 * 60) {
                    std::thread::sleep(Duration::from_secs(5));
                }
                if !immich::ping() {
                    return Err(failed(
                        "the photo service did not start on the encrypted archive; the unencrypted copy was kept".into(),
                    ));
                }
                say(&job::Update::step("cleanup", "Deleting the unencrypted copy…", 98));
                archive::encrypt_cleanup().map_err(failed)?;
                index::set_encrypt_step(None).map_err(failed)?;
                // The security chip opens it from now on (only now: a cut-off
                // run must ask for the password to resume; storage review M1).
                index::tpm_refresh(&pw);
                // An important change: the owner sees it in the messages and
                // on the sign-in page until they close it (flow 0.2.88).
                events::record(events::Event {
                    at: events::now(),
                    kind: "encryption.on",
                    disk: String::new(),
                    size_bytes: 0,
                    mode: None,
                    fs: None,
                    result: "done",
                    code: None,
                });
                say(&job::Update::step("done", "Everything is encrypted now.", 100));
                Ok(())
            });
            index::set_encrypting(false);
            if res.is_ok() {
                me.main_password_typed(&pw);
            } else {
                // Back to a working gallery on whatever archive is in place;
                // nothing is deleted, and it can be started again (M4).
                if let Err(e) = archive::encrypt_rollback() {
                    eprintln!("alpd: encrypt: the archive could not be put back: {e}");
                }
                systemctl(&["start", "--no-block", immich::UNIT]);
            }
            me.finish(&res);
        });
        answer
    }

    /// `POST recovery/check` (T40): do the typed words (and passphrase) open
    /// this archive? Nothing changes; wrong answers count like passwords.
    fn recovery_check(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let typed = zeroize::Zeroizing::new(
            b.get("recovery_key")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        );
        let passphrase = zeroize::Zeroizing::new(
            b.get("passphrase")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        );
        self.password_wait()?;
        let RecoveryInput::Secret(secret) = recovery_input(&typed, &passphrase)? else {
            return Err(Fail::new(
                "recovery.old_archive",
                "This is an old 64-letter key; it cannot be checked here.",
            ));
        };
        let ok = archive::check_recovery(&secret).map_err(|e| recovery_fail(&e))?;
        if ok {
            *lock(&self.tries) = Tries::default();
        } else {
            lock(&self.tries).failed();
        }
        Ok(Response::json(200, &json!({"opens": ok})))
    }

    /// It asks the archive's disk, so another thread does (review R3); what
    /// it said last stands for 10 s, and longer while the disk hangs.
    fn has_recovery(&self) -> bool {
        self.expire_pending_recovery();
        self.recovery
            .ask(
                Duration::from_secs(10),
                Duration::from_secs(3),
                self.rec.has,
            )
            // Not known: no word that the recovery code is missing.
            .is_none_or(|c| *c.value)
    }

    fn gallery(&self, req: &Request, empty_trash: bool) -> Result<Response, Fail> {
        let b = body(req)?;
        let pw = zeroize::Zeroizing::new(
            field(&b, "password")?
                .as_str()
                .ok_or_else(|| Fail::new("request.json", "\"password\" must be text."))?
                .to_string(),
        );
        let ids: Vec<String> = if empty_trash {
            vec![]
        } else {
            let ids: Vec<String> = field(&b, "ids")?
                .as_array()
                .ok_or_else(|| Fail::new("request.json", "\"ids\" must be a list."))?
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
            if ids.is_empty() || ids.len() > 1000 {
                return Err(Fail::new("request.json", "Give 1 to 1000 ids."));
            }
            ids
        };
        self.check_password(&pw)?;
        if !archive::is_open() {
            return Err(not_open());
        }
        lock(&self.immich).look_again();
        if empty_trash {
            // Imported files: noted now, erased once the service is done.
            bin_files::look()?;
            immich::empty_trash()?;
            Ok(Response::json(200, &json!({})))
        } else {
            let n = immich::trash_assets(&ids)?;
            Ok(Response::json(200, &json!({"deleted": n})))
        }
    }

    /// `POST gallery/trash/restore` `{"ids": [...]}`: the recycle bin's
    /// Restore in Files (demo 0.38). Puts photos back from the photo
    /// service's trash; no password, as nothing is lost by it. Every id
    /// must look like one of the service's ids.
    fn restore(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let list = field(&b, "ids")?
            .as_array()
            .ok_or_else(|| Fail::new("request.json", "\"ids\" must be a list."))?;
        let ids: Vec<String> = list.iter().filter_map(immich::safe_id).collect();
        if ids.len() != list.len() || ids.is_empty() || ids.len() > 1000 {
            return Err(Fail::new("request.json", "Give 1 to 1000 ids."));
        }
        if !archive::is_open() {
            return Err(not_open());
        }
        lock(&self.immich).look_again();
        immich::restore_assets(&ids)?;
        Ok(Response::json(200, &json!({"restored": ids.len()})))
    }

    /// Background: the hardware check, the Wi-Fi network every 3 s and the
    /// battery every 30 s. Before
    /// alpha 0.2.2 the check ran before alpd listened, so anything slow in
    /// it left the kiosk on an empty page (T28). Each step is logged with
    /// its time, so a slow one shows in the boot log on the stick.
    pub fn watch_hardware(self: &Arc<Self>) {
        let hardware = Arc::clone(&self.hardware);
        std::thread::spawn(move || {
            let t = Instant::now();
            eprintln!("alpd: hardware check started");
            // A panic in the check must still end `pending`, or the welcome
            // screen waits for it forever.
            let v = std::panic::catch_unwind(hardware_json).unwrap_or_else(|_| {
                eprintln!("alpd: hardware check panicked");
                json!({"machine": "", "verdict": "note", "checks": [], "report_file": null,
                       "specs": null})
            });
            *lock(&hardware) = v;
            eprintln!(
                "alpd: hardware check done in {} ms",
                t.elapsed().as_millis()
            );
        });
        let ssid = Arc::clone(&self.ssid);
        std::thread::spawn(move || {
            loop {
                let v = wifi::device().as_deref().and_then(wifi::connected_ssid);
                *lock(&ssid) = v;
                std::thread::sleep(Duration::from_secs(3));
            }
        });
        let battery = Arc::clone(&self.battery);
        std::thread::spawn(move || {
            let mut first = true;
            loop {
                let t = Instant::now();
                let v = battery_json(Path::new("/sys"));
                if first || t.elapsed() > Duration::from_secs(5) {
                    eprintln!("alpd: battery read in {} ms", t.elapsed().as_millis());
                    first = false;
                }
                *lock(&battery) = v;
                std::thread::sleep(Duration::from_secs(30));
            }
        });
    }

    /// Background: pause Immich when the index or the archive is full,
    /// start it again when there is room (owner: never run full).
    /// The server certificate lives 90 days (ADR 0017): every 5 minutes, while
    /// the index is open, it is renewed when it expires within 30 days or
    /// misses one of this computer's home network addresses (Wi-Fi joined
    /// after the photo service started, a new address from the router), and
    /// what nginx really sends is checked (0.2.5 field report; cheap when
    /// nothing changed). The device allowlist is rewritten every 12 hours.
    /// At start: the person's kept answer about the hardware clock
    /// (`clock/base`) is applied again while the network has not set it.
    pub fn clock_start(&self) {
        let p = lock(&self.prefs);
        clock::apply_kept(p.clock_local, p.time_zone.as_deref());
    }

    /// Idle phone sessions are removed once a day (T63).
    pub fn watch_certificate(self: &Arc<Self>) {
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(60));
            let mut last_map: Option<Instant> = None;
            let mut last_idle: Option<Instant> = None;
            loop {
                // T63: once a day, phone sessions not used for 60 days are
                // signed out, but only while the clock was set from the
                // network: a clock that runs months ahead (0.2.5-test1 saw
                // one hours ahead) would sign every phone out.
                let synced = clock_json()["synced"] == json!(true);
                if index::is_open()
                    && synced
                    && last_idle.is_none_or(|t| t.elapsed() >= Duration::from_secs(24 * 3600))
                    && immich::state() == immich::State::Ready
                {
                    let now = clock_json()["now"].as_u64().unwrap_or(0);
                    match immich::remove_idle_sessions(now) {
                        Ok(n) if n > 0 => eprintln!("alpd: phone: {n} idle device(s) signed out"),
                        Ok(_) => {}
                        Err(e) => eprintln!("alpd: phone: idle devices not checked: {}", e.message),
                    }
                    last_idle = Some(Instant::now());
                }
                if index::is_open() && immich::state() == immich::State::Ready {
                    immich::sign_out_removed();
                }
                if index::is_open() {
                    // Failures are logged by tls::ensure; the phone screen shows them.
                    let _ = immich::certificate_for(&live::addresses(&live::ports()));
                    if last_map.is_none_or(|t| t.elapsed() >= Duration::from_secs(12 * 3600)) {
                        if let Err(e) = pairing::write_map() {
                            eprintln!("alpd: device allowlist: {}", e.message);
                        }
                        last_map = Some(Instant::now());
                    }
                }
                std::thread::sleep(Duration::from_secs(300));
            }
        });
    }

    /// Background: the Immich block for the state, every 2 s.
    pub fn watch_immich(self: &Arc<Self>) {
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            loop {
                me.refresh_immich();
                std::thread::sleep(Duration::from_secs(2));
            }
        });
        // Its own thread: these wait for the photo service, the state
        // above must not (ADR 0025).
        let slow = Arc::clone(self);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(5));
                immich_restore::tick();
                immich_restore::backup_tick();
                slow.clock_confirmed(clock::synced());
                immich::trash_waits(!clock::may_delete_by_age());
                // While the backup is at risk nothing is deleted.
                if !slow.critical() {
                    bin_files::tick();
                }
                immich::imports_tick();
            }
        });
        let me = Arc::clone(self);
        work_list::watch(move || index::is_open() && lock(&me.immich).state["state"] == "ready");
        // The settings kept on the archive (ADR 0041).
        if self.require_index {
            let settings = self.kept_settings();
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(60));
                    settings.with(sysbackup::tick);
                }
            });
        }
        // People in photos: the timer follows the person's switch and the
        // photo service (ADR 0052); never started otherwise.
        if self.require_index {
            std::thread::spawn(|| {
                loop {
                    std::thread::sleep(Duration::from_secs(30));
                    live_faces::Faces::live().tick();
                }
            });
            // Slower background work while the computer is hot.
            std::thread::spawn(crate::live_heat::watch);
            // The graphics card for smart search (ADR 0060).
            self.watch_card();
            // Smart search: on by default once where the box can run it,
            // and the model server follows the switch and the photo service.
            let me = Arc::clone(self);
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(30));
                    me.card_sync();
                    live_ml::Ml::live().tick(me.rating(), live_ml::memory(), live_ml::available());
                }
            });
        }
    }

    /// Background (owner report 0.2.89: the archive's disk looked locked
    /// after a restart): the archive opens once at start (`auto_unlock`, or
    /// `unlock` after the password). A USB disk that shows up later (slow to
    /// spin up, or plugged in afterwards) was never opened. Every 5 s, when
    /// that open failed and the archive's disk is here now as another
    /// plug-in than the failed open saw, start the archive unit again
    /// (`archive::retry_open`); the photo service follows as at start.
    /// Never while something else owns the archive (`archive_busy`).
    pub fn watch_archive_disk(self: &Arc<Self>) {
        if !self.require_index {
            return;
        }
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let mut away = 0u32;
            loop {
                std::thread::sleep(Duration::from_secs(5));
                // A mirror's disk that dropped out while the archive is open.
                repair::look();
                // Every disk is unplugged: a phone must not be told that a
                // photo is saved. At the second look, so a disk that only
                // resets does not stop anything. Kept until the archive opens
                // again, which starts the photo service: the mount stays dead
                // when the disk is back.
                away = plug::look(away);
                if plug::gone() && !me.archive_busy() && immich::unit_running() {
                    eprintln!("alpd: the archive's disk is unplugged; stopping the photo service");
                    systemctl(&["stop", immich::UNIT]);
                }
                // The cheap facts first: systemd and the disk list are asked
                // only while the archive is set up, unlocked and closed.
                let (index_open, set_up, open) = (
                    index::is_open(),
                    archive::record().is_some(),
                    archive::is_open(),
                );
                if !index_open || !set_up || open || me.archive_busy() {
                    continue;
                }
                let unit_failed = Command::new("systemctl")
                    .args(["is-failed", "--quiet", ARCHIVE_UNIT])
                    .status()
                    .is_ok_and(|s| s.success());
                let now = if unit_failed {
                    archive::archive_disk_key()
                } else {
                    None
                };
                let tried = std::fs::read_to_string(archive::OPEN_TRIED).unwrap_or_default();
                let tried = Some(tried.trim()).filter(|t| !t.is_empty());
                // Asked again right before the start, under the job lock: a
                // job, power off or an encryption that began meanwhile wins
                // (a job takes this lock to start).
                let jobs = lock(&me.archive_job);
                let f = archive::OpenRetry {
                    index_open: index::is_open(),
                    set_up,
                    open: archive::is_open(),
                    busy: Job::running(&jobs) || me.archive_busy_but_jobs(),
                    unit_failed,
                    disk_now: now.as_deref(),
                    tried,
                };
                if archive::retry_open(f) {
                    eprintln!(
                        "alpd: the archive's disk is here now ({}); opening the archive again",
                        now.as_deref().unwrap_or_default()
                    );
                    systemctl(&["start", "--no-block", ARCHIVE_UNIT]);
                    systemctl(&["start", "--no-block", immich::UNIT]);
                }
                drop(jobs);
            }
        });
    }

    /// Something owns the archive now, so the watcher leaves it alone: an
    /// archive job, or [`Self::archive_busy_but_jobs`].
    fn archive_busy(&self) -> bool {
        Job::running(&lock(&self.archive_job)) || self.archive_busy_but_jobs()
    }

    /// Power off or restart, an encryption that runs or goes on after the
    /// password (`unlock` starts no archive then), or systemd stopping.
    fn archive_busy_but_jobs(&self) -> bool {
        lock(&self.power_job).is_some()
            || index::encrypting()
            || index::encrypt_step().is_some()
            || Command::new("systemctl")
                .arg("is-system-running")
                .output()
                .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "stopping")
    }

    /// May alpd start the photo service on its own now? Never while a job
    /// owns the archive: Start over and encrypting stop the photo service
    /// first, and one that came back a moment later would open the disks
    /// again while they are being closed. Nor onto the mount of a disk that
    /// was unplugged. `jobs`: the job slot, held by the
    /// caller until the start is asked for (a job takes it to begin).
    fn photos_may_start(&self, jobs: &Option<Job>) -> bool {
        !Job::running(jobs)
            && lock(&self.power_job).is_none()
            && !index::encrypting()
            && !plug::gone()
    }

    /// Ask for the photo service unless [`Self::photos_may_start`] says no.
    fn start_photos_if_idle(&self) -> bool {
        let jobs = lock(&self.archive_job);
        let may = self.photos_may_start(&jobs);
        if may {
            systemctl(&["start", "--no-block", immich::UNIT]);
        }
        may
    }

    /// Anything that copies files into or out of the archive.
    fn copying() -> bool {
        importjob::working() || export::working() || secret_move::working()
    }

    /// Background: the Secret folder closes when it was not used for a
    /// while, or whoever opened it is not signed in any more; what is left
    /// of a deleted one goes once the archive is open.
    fn watch_secret(self: &Arc<Self>) {
        if !self.require_index {
            return;
        }
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let mut was_open = false;
            loop {
                std::thread::sleep(Duration::from_secs(1));
                let open = archive::is_open();
                if open && !was_open {
                    std::thread::spawn(secret::tidy);
                    importjob::list_cut(None);
                    wifi::renew_quirks();
                }
                was_open = open;
                if secret::is_mounted() && live_admin_shell::at_a_console() {
                    secret::lock(true);
                }
                secret::tick(&|by| me.console_session().as_deref() == by);
            }
        });
    }

    /// Who is signed in at the screen now: the session's own word, or
    /// `None` where there is nothing to sign in with.
    fn console_session(&self) -> Option<String> {
        let idle = console_idle(self.idle_lock(), !archive::setup_done());
        let c = lock(&self.console);
        let fresh = c.last.is_some_and(|t| t.elapsed() < idle);
        c.token
            .as_ref()
            .map(|t| if fresh { t.to_string() } else { String::new() })
    }

    /// Into the open Secret folder.
    fn secret_enter(&self) -> Result<secret::Hold, Fail> {
        screen_only()?;
        self.need_open()?;
        secret::enter(self.console_session().as_deref(), false)
    }

    /// For what a look found: when that goes into the Secret folder, only
    /// while the folder is open for this screen.
    fn import_way(&self) -> Result<Option<secret::Hold>, Fail> {
        self.need_open()?;
        importjob::for_secret()
            .then(|| self.secret_enter())
            .transpose()
    }

    /// `secret/…` (ADR 0037): only on the screen's own socket, and only for
    /// a signed-in console (both checked before this).
    fn secret_route(self: &Arc<Self>, route: &str, req: &Request) -> Result<Response, Fail> {
        let r = self.secret_step(route, req);
        // Why there is no folder, for the journal of this start: the lines of
        // the folder are left out of every saved report (ADR 0057). Never what
        // was typed, only the name of the refusal.
        if route == "secret/create"
            && let Err(f) = &r
        {
            eprintln!("alpd: secret folder: making it was refused: {}", f.key);
        }
        r
    }

    fn secret_step(self: &Arc<Self>, route: &str, req: &Request) -> Result<Response, Fail> {
        let ok = || Response::json(200, &json!({}));
        screen_only()?;
        self.need_open()?;
        // Encrypt later copies the whole archive for hours, Start over
        // deletes it: nobody opens or changes the folder then.
        // (Looking into it is refused by `enter`.)
        let looks = matches!(
            route,
            "secret/lock"
                | "secret/move/stop"
                | "secret/list"
                | "secret/find"
                | "secret/view"
                | "secret/move/find"
        );
        if !looks && self.archive_busy() {
            return Err(Fail::new("archive.busy", "The archive is busy."));
        }
        if matches!(
            route,
            "secret/move" | "secret/move/go-on" | "secret/remove" | "secret/returned/delete"
        ) {
            secret::may_change()?;
        }
        match route {
            "secret/create" => self.secret_create(req),
            "secret/unlock" => self.secret_unlock(req),
            "secret/password" => self.secret_password(req),
            "secret/lock" => {
                let b = body(req)?;
                secret::lock(b["stop"] == true);
                Ok(ok())
            }
            "secret/delete/confirm" => self.secret_delete_confirm(req),
            "secret/delete" => {
                let b = body(req)?;
                let given = b["confirm"].as_str().unwrap_or_default().to_string();
                if !lock(&self.confirms).take(SECRET_CONFIRM_ID, SECRET_CONFIRM_ID, &given) {
                    return Err(Fail::new(
                        "format.confirm_stale",
                        "This took too long, or something changed. Type the password again.",
                    ));
                }
                secret::delete()?;
                eprintln!("alpd: the Secret folder was deleted");
                Ok(ok())
            }
            "secret/list" => live_secret::list(&self.secret_enter()?, &*body(req)?),
            "secret/find" => live_secret::find(&self.secret_enter()?, &*body(req)?),
            "secret/view" => live_secret::view(&self.secret_enter()?, req),
            "secret/remove" => live_secret::remove(&self.secret_enter()?, &*body(req)?),
            "secret/out" => live_secret::out(self.secret_enter()?, &*body(req)?),
            "secret/move" => {
                let b = body(req)?;
                self.import_may()?;
                live_secret::start_move(self.secret_enter()?, &b)
            }
            "secret/move/find" => live_secret::find_move(&self.secret_enter()?, &*body(req)?),
            "secret/move/go-on" => {
                body(req)?;
                self.import_may()?;
                live_secret::go_on(self.secret_enter()?)?;
                Ok(ok())
            }
            "secret/move/stop" => {
                body(req)?;
                secret_move::stop();
                Ok(ok())
            }
            "secret/returned/delete" => {
                body(req)?;
                self.not_critical()?;
                secret_move::delete_returned(self.secret_enter()?);
                Ok(Response::json(202, &json!({})))
            }
            _ => Err(Fail::new("request.not_found", "Not found.")),
        }
    }

    /// `POST secret/create {password}`: the folder's own new password. There
    /// is no other way in (owner, 2026-12-22).
    fn secret_create(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let pw = password_field(req)?;
        no_maintenance()?;
        self.import_may()?;
        if secret::exists() {
            return Err(Fail::new(
                "secret.exists",
                "There is a Secret folder already.",
            ));
        }
        let by = self.secret_session()?;
        self.secret_new_password(&pw)?;
        // The count of wrong tries belonged to an earlier folder.
        let me = Arc::clone(self);
        secret::create_within(SECRET_WAIT, &pw, by.clone(), move || me.secret_right())?;
        self.secret_still(&by)?;
        eprintln!("alpd: a Secret folder was made");
        Ok(Response::json(200, &json!({})))
    }

    /// May this be the folder's password? The ALP-OS Password may not: then
    /// it would protect from nobody who knows that one.
    fn secret_new_password(&self, pw: &str) -> Result<(), Fail> {
        secret::check_new(pw)?;
        self.password_wait()?;
        if index::protection() == "none" {
            return Ok(());
        }
        match (self.password_ok)(pw) {
            Ok(()) => Err(Fail::new(
                "secret.password_same",
                "Choose a password that is not your ALP-OS Password.",
            )),
            // Counted: else anybody could try the ALP-OS Password here
            // without end. The next sign-in takes it back.
            Err(e) if e.key == "password.wrong" => {
                lock(&self.tries).failed();
                Ok(())
            }
            // Not known is not "another one".
            Err(e) => Err(e),
        }
    }

    /// `POST secret/unlock {password}`.
    fn secret_unlock(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let pw = password_field(req)?;
        no_maintenance()?;
        let by = self.secret_session()?;
        self.secret_try(|| {
            // Asked again: a wrong try before this one can take a while.
            no_maintenance()?;
            secret::open(&pw, by.clone())
        })?;
        self.secret_right();
        self.secret_still(&by)?;
        eprintln!("alpd: the Secret folder was opened");
        // What a move left undone, and photos that a phone sent again.
        let quiet = || {
            secret::may_change()?;
            secret::enter(self.console_session().as_deref(), true)
        };
        if self.import_may().is_ok()
            && let Ok(way) = quiet()
            && let Err(f) = live_secret::go_on(way)
        {
            eprintln!("alpd: secret folder: the move does not go on: {}", f.key);
        }
        if let Ok(way) = quiet() {
            importjob::list_cut(Some(way));
        }
        if let Ok(way) = quiet() {
            secret_move::look_for_returned(way);
        }
        Ok(Response::json(200, &json!({})))
    }

    /// The folder's own count of wrong tries: whoever knows the ALP-OS
    /// Password, which takes the other one back, is who it has to resist.
    /// It outlives a restart, and a try counts before it is known to be
    /// wrong: pulling the plug at the right moment takes none back.
    fn secret_try(&self, f: impl FnOnce() -> Result<(), Fail>) -> Result<(), Fail> {
        static ONE: Mutex<()> = Mutex::new(());
        let _one = lock(&ONE);
        {
            let mut t = lock(&self.secret_tries);
            if t.failures == 0 && self.require_index {
                *t = Tries::after(secret::kept_tries());
            }
            match t.wait() {
                0 => {}
                wait => return Err(wait_fail(wait)),
            }
            if self.require_index {
                secret::keep_tries(t.failures.saturating_add(1));
            }
        }
        f().inspect_err(|f| {
            let mut t = lock(&self.secret_tries);
            if f.key == "password.wrong" {
                t.failed();
            } else if self.require_index {
                secret::keep_tries(t.failures);
            }
        })
    }

    /// The folder's password was typed: the count starts again.
    fn secret_right(&self) {
        *lock(&self.secret_tries) = Tries::default();
        if self.require_index {
            secret::keep_tries(0);
        }
    }

    /// Who opens the folder: the session that is signed in now, or nobody
    /// where there is nothing to sign in with.
    fn secret_session(&self) -> Result<Option<String>, Fail> {
        let by = self.console_session();
        if by.as_deref().unwrap_or_default().is_empty() && index::protection() != "none" {
            return Err(Fail::new("console.locked", "Sign in first."));
        }
        Ok(by)
    }

    /// The screen was locked while the folder was being opened: it closes.
    fn secret_still(&self, by: &Option<String>) -> Result<(), Fail> {
        if self.console_session() == *by {
            return Ok(());
        }
        secret::lock(false);
        Err(Fail::new("console.locked", "Sign in first."))
    }

    /// `POST secret/password {password, new}`: another password for it.
    fn secret_password(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let pw = password_field(req)?;
        let new = zeroize::Zeroizing::new(
            field(&b, "new")?
                .as_str()
                .ok_or_else(|| Fail::new("request.json", "\"new\" must be text."))?
                .to_string(),
        );
        secret::check_new(&new)?;
        // The old one first: else the word about the new one would tell
        // anybody whether a guess is the ALP-OS Password.
        self.secret_try(|| secret::check(&pw))?;
        self.secret_right();
        self.secret_new_password(&new)?;
        secret::change(&pw, &new)?;
        eprintln!("alpd: the Secret folder has a new password");
        Ok(Response::json(200, &json!({})))
    }

    /// `POST secret/delete/confirm {password}`, from Settings, Advanced: the
    /// ALP-OS Password, not the folder's own (owner, 2026-12-22). The
    /// answer's `confirm` is for one `secret/delete`. An archive without a
    /// password lets whoever sits here delete it, as it does the archive.
    fn secret_delete_confirm(&self, req: &Request) -> Result<Response, Fail> {
        let pw = password_field(req)?;
        if !secret::exists() {
            return Err(Fail::new("secret.none", "There is no Secret folder."));
        }
        if index::protection() != "none" {
            self.check_password(&pw)?;
        }
        let token = lock(&self.confirms)
            .issue(SECRET_CONFIRM_ID, SECRET_CONFIRM_ID.into())
            .ok_or_else(|| Fail::new("internal", "The confirmation could not be prepared."))?;
        Ok(Response::json(200, &json!({"confirm": token})))
    }

    /// Background: carries out the check of all files that the person asked
    /// for ([`poolcheck`]). None begins by itself (ADR 0082).
    fn watch_pool_check(self: &Arc<Self>) {
        if !self.require_index {
            return;
        }
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            loop {
                poolcheck::wait();
                me.pool_check_look();
            }
        });
    }

    fn pool_check_look(&self) {
        poolcheck::tick(self.archive_busy() || immich_restore::working() || Self::copying());
    }

    pub fn watch_space(self: &Arc<Self>) {
        self.watch_pool_check();
        self.watch_disk_add();
        self.watch_secret();
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            loop {
                me.room_look();
                std::thread::sleep(Duration::from_secs(30));
            }
        });
    }

    /// How much room is left now, and what follows from it. No lock is held
    /// while the photo service stops (up to 90 s).
    fn room_look(&self) -> Room {
        let before = *lock(&self.room);
        if !index::is_open() || !archive::is_open() {
            return before;
        }
        let of = [index::MNT, archive::FILES_MNT];
        let Some(now) = live_room::worst(before, of.iter().filter_map(|m| index::usage(m))) else {
            return before;
        };
        *lock(&self.room) = now;
        if now != before {
            eprintln!("alpd: room on the disks: {before:?} -> {now:?}");
        }
        self.upload_pause.full(now != Room::Enough);
        // At every look: others may have started it since.
        if now == Room::Stopped && !immich::unit_inactive() {
            systemctl(&["stop", immich::UNIT]);
        } else if before == Room::Stopped && now != Room::Stopped && !self.start_photos_if_idle() {
            // Something owns the archive: tried again at the next look.
            *lock(&self.room) = Room::Stopped;
        }
        now
    }

    /// T54: the archive disk's health (SMART, every 5 minutes) and the
    /// phone-upload pause while the status is critical (review R6, R7: set
    /// by these checks only, cleared only when a later check passes: a disk
    /// that does not answer did not pass, [`disks::ArchiveHealth`]).
    pub fn watch_status(self: &Arc<Self>) {
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let mut n = 0u32;
            let mut health = disks::ArchiveHealth::default();
            loop {
                std::thread::sleep(Duration::from_secs(60));
                if n.is_multiple_of(5) {
                    let h = health.look(archive::is_open());
                    let mut cur = lock(&me.archive_health);
                    if *cur != h {
                        eprintln!("alpd: archive disk health: {}", h.unwrap_or("unknown"));
                        *cur = h;
                    }
                }
                n = n.wrapping_add(1);
                me.upload_pause.critical(me.critical());
            }
        });
    }

    /// Is the status critical right now (from alpd's own checks)? For the
    /// threads that watch: it looks itself, however long that takes.
    fn critical(&self) -> bool {
        self.critical_in(&self.full_state())
    }

    fn critical_in(&self, v: &Value) -> bool {
        alerts(v, *lock(&self.archive_health))
            .iter()
            .any(|a| a["level"] == "critical")
    }

    /// The same for a request. While the disks do not answer, what they said
    /// last counts; when they never did, nothing is deleted.
    fn critical_now(self: &Arc<Self>) -> bool {
        let me = Arc::clone(self);
        self.states[0]
            .ask(Duration::ZERO, STATE_WAIT, move || me.whole(false))
            .is_none_or(|c| self.critical_in(&c.value.v))
    }

    /// Refuse what would change the archive while it is at risk (R6:
    /// formatting another disk, recovery, export, Files and check stay
    /// allowed).
    fn not_critical(self: &Arc<Self>) -> Result<(), Fail> {
        if self.critical_now() {
            return Err(Fail::new(
                "archive.critical",
                "The backup is at risk. Fix the problem shown first; until then nothing is deleted or added.",
            ));
        }
        Ok(())
    }

    /// `POST media/import/look {media, folders?, into?}`: what is on the disk
    /// (or in these folders, each a list of names) that the archive lacks.
    /// `into: "secret"`: that the open Secret folder lacks, for it.
    fn import_look(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let media = field(&b, "media")?
            .as_str()
            .ok_or_else(|| Fail::new("request.json", "\"media\" must be text."))?
            .to_string();
        let folders = b
            .get("folders")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        if folders.len() > 1000 {
            return Err(Fail::new("request.json", "Give at most 1000 folders."));
        }
        let only = folders
            .iter()
            .map(|f| live_media::path_names(f).map(|n| n.iter().collect()))
            .collect::<Result<Vec<PathBuf>, Fail>>()?;
        self.import_may()?;
        let way = if b["into"] == "secret" {
            secret::may_change()?;
            Some(self.secret_enter()?)
        } else {
            None
        };
        importjob::look(&media, only, way)?;
        Ok(Response::json(202, &json!({})))
    }

    /// `POST media/import/start {folders?}` or `{picked}`: copy what the last
    /// look found, all of it, or only those of `state.import.folders` (by
    /// number), or the files chosen one by one. `look`: `state.import.look` of
    /// the page the choice was made on; another one is refused.
    fn import_start(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let picked = match b.get("folders") {
            _ if !b["picked"].is_null() => Choice::Files(live_files::import_picked(&b["picked"])?),
            None | Some(Value::Null) => Choice::All,
            Some(v) => Choice::Folders(
                v.as_array()
                    .and_then(|a| {
                        a.iter()
                            .map(|n| n.as_u64().and_then(|n| usize::try_from(n).ok()))
                            .collect::<Option<Vec<_>>>()
                    })
                    .ok_or_else(|| {
                        Fail::new("request.json", "\"folders\" must be a list of numbers.")
                    })?,
            ),
        };
        self.import_may()?;
        let way = self.import_way()?;
        if way.is_some() {
            secret::may_change()?;
        }
        importjob::start(b["look"].as_u64(), picked, way)?;
        Ok(Response::json(202, &json!({})))
    }

    /// Nothing is added to an archive at risk, or while something else owns
    /// it (an encryption, a repair, switching off).
    fn import_may(self: &Arc<Self>) -> Result<(), Fail> {
        self.need_open()?;
        self.not_critical()?;
        if self.archive_busy() {
            return Err(Fail::new("archive.busy", "The archive is busy."));
        }
        Ok(())
    }

    fn need_open(&self) -> Result<(), Fail> {
        if !self.require_index || index::is_open() {
            Ok(())
        } else {
            Err(locked())
        }
    }

    /// Installing from the start stick: signed in, or first start before
    /// any password exists. The place step ("install or keep running from
    /// the stick") comes before the password, so the disk list must answer
    /// then (laptop report 0.2.81: an empty list asking for a password).
    /// Same rule as `console_open`: in "setup" there is nothing to sign in
    /// with yet; the installer checks the disks again before writing. The
    /// Where page's read-only list (`archive/candidates`) uses it too.
    /// Every [`INSTALL_TARGET`] call: [`stick_in_setup`] for this stick.
    fn need_stick_setup(&self) -> Result<(), Fail> {
        let state = if self.require_index {
            index::lock_state()
        } else {
            "setup"
        };
        stick_in_setup(self.require_index, state)
    }

    /// On the stick, signed in, and nothing of an archive yet: after one
    /// failed to open, another disk or secret is tried.
    fn need_stick_without_archive(&self) -> Result<(), Fail> {
        self.need_open()?;
        if self.on_stick() == Some(true) && pool::record().is_none() && !pool::seed_waiting() {
            return Ok(());
        }
        Err(Fail::new(
            "archive.exists",
            "There is an archive on this computer already.",
        ))
    }

    fn need_install(&self) -> Result<(), Fail> {
        let state = if self.require_index {
            index::lock_state()
        } else {
            "open"
        };
        setup_or_open(self.require_index, state)
    }

    /// [`gallery_wait`] for this computer, now.
    fn gallery_wait_now(&self) -> Option<Fail> {
        let paused = *lock(&self.room) != Room::Enough;
        let ready = immich::family_ready();
        let refused = lock(&self.family.last_error).is_some();
        gallery_wait(paused, &lock(&self.immich).state, ready, refused)
    }

    /// The one rule for offering a pairing code (`pair/open`).
    fn may_pair(&self) -> Result<(), Fail> {
        let wait = self.gallery_wait_now();
        // The photo service starts only with the archive: with none open,
        // that is the thing to say (laptop report 0.2.88).
        let state = lock(&self.immich).state["state"].clone();
        if wait.is_none() || matches!(state.as_str(), None | Some("off")) {
            self.need_archive_for_phones()?;
        }
        wait.map_or(Ok(()), Err)
    }

    /// Phones connect to the photo service, which (with nginx) starts
    /// only once the archive is open.
    fn need_archive_for_phones(&self) -> Result<(), Fail> {
        if self.archive_state()["state"] == "open" {
            Ok(())
        } else {
            Err(no_archive_for_phones())
        }
    }

    fn password_setup(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let r = self.password_set_up(req)?;
        keep_new_name(&*body(req)?);
        Ok(r)
    }

    /// `POST archive/name {name, password}` (feature `archive_name`):
    /// "Rename archive" (demo 0.28, Backup Disk).
    fn archive_name(&self, req: &Request) -> Result<Response, Fail> {
        let name = new_name(&*body(req)?, "name")?
            .flatten()
            .ok_or_else(name_refused)?;
        let pw = password_field(req)?;
        self.check_password(&pw)?;
        if !archive::is_open() {
            return Err(Fail::new("archive.not_open", "The archive is not open."));
        }
        // An encryption copies every file and compares them at the end.
        if Job::running(&lock(&self.archive_job)) {
            return Err(Fail::new("archive.busy", "The archive is busy."));
        }
        name::rename(&name).map_err(|e| {
            eprintln!("alpd: rename the archive: {e}");
            Fail::new(
                "archive.name_failed",
                "The new name could not be saved. The archive keeps its name.",
            )
        })?;
        Ok(Response::json(200, &json!({"name": name})))
    }

    fn password_set_up(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        new_name(&b, "archive_name")?;
        // One setup at a time, and never while a reset is still erasing the
        // stick: setup may finish a cut-off wipe itself, and two wipes of the
        // same partition destroy the new index (QA review 0.2.5, finding 1).
        if Job::running(&lock(&self.archive_job)) {
            return Err(setup_busy());
        }
        let Ok(_one) = SETUP.try_lock() else {
            return Err(setup_busy());
        };
        // ADR 0016: "none" (no password) and "console" (a password for the
        // console only) leave everything unencrypted; anything else, or no
        // field (older UI), is the encrypted index.
        let protection = b
            .get("protection")
            .and_then(Value::as_str)
            .unwrap_or("password");
        let pw = match b.get("password") {
            Some(Value::String(p)) if protection == "none" && !p.is_empty() => {
                return Err(Fail::new(
                    "request.json",
                    "No password goes with \"protection\": \"none\".",
                ));
            }
            Some(Value::String(p)) if protection != "none" => {
                Some(zeroize::Zeroizing::new(p.clone()))
            }
            None | Some(Value::Null) | Some(Value::String(_)) if protection == "none" => None,
            None => {
                return Err(Fail::new(
                    "request.json",
                    "The request misses \"password\".",
                ));
            }
            Some(_) => return Err(Fail::new("request.json", "\"password\" must be text.")),
        };
        if matches!(protection, "none" | "console") {
            if protection == "console" && pw.is_none() {
                return Err(Fail::new(
                    "request.json",
                    "The request misses \"password\".",
                ));
            }
            let pw = if protection == "none" { None } else { pw };
            index::setup_plain(pw.as_deref().map(|p| p.as_str()), &mut |s| {
                eprintln!("alpd: {s}")
            })?;
            systemctl(&["start", "alp-live-index.service"]);
            unpack_after_archive(self);
            match &pw {
                Some(p) => {
                    self.main_password_typed(p);
                    if let Err(e) = admin::set_password(p) {
                        eprintln!("alpd: maintenance login not set: {e}");
                    }
                }
                None => {
                    if let Some(p) = index::phone_password() {
                        self.main_password_typed(&p);
                    }
                }
            }
            return Ok(self.sign_in(Response::json(200, &json!({}))));
        }
        let pw = pw.ok_or_else(|| Fail::new("request.json", "The request misses \"password\"."))?;
        index::check_password(&pw)?;
        index::setup(&pw, &mut |s| eprintln!("alpd: {s}"))?;
        systemctl(&["start", "alp-live-index.service"]);
        unpack_after_archive(self);
        self.main_password_typed(&pw);
        if let Err(e) = admin::set_password(&pw) {
            eprintln!("alpd: maintenance login not set: {e}");
        }
        Ok(self.sign_in(Response::json(200, &json!({}))))
    }

    fn unlock(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let pw = zeroize::Zeroizing::new(
            field(&b, "password")?
                .as_str()
                .ok_or_else(|| Fail::new("request.json", "\"password\" must be text."))?
                .to_string(),
        );
        self.password_wait()?;
        if index::is_open() {
            // The chip opened it already: only sign in.
            self.check_password(&pw)?;
            return Ok(self.sign_in(Response::json(200, &json!({}))));
        }
        // One opening at a time (two sign-ins at once, or the lock screen and
        // the web console): the second is told to wait, never runs cryptsetup
        // beside the first. Finishing a cut-off encryption can take long.
        // A planned restart's one-time key opening the index is waited for
        // (seconds); the password is then checked (crypto review 2026-12-22).
        let Some(_one) = index::opening_lock() else {
            return Err(Fail::new(
                "index.busy",
                "ALP-OS is opening your archive already. Please wait a moment and try again.",
            ));
        };
        if index::is_open() {
            // Opened by the call that held the lock: only sign in.
            self.check_password(&pw)?;
            return Ok(self.sign_in(Response::json(200, &json!({}))));
        }
        match index::unlock(&pw) {
            Ok(()) => {
                *lock(&self.tries) = Tries::default();
                systemctl(&["start", "alp-live-index.service"]);
                if index::encrypt_step().is_some() {
                    // Encrypt later was cut off (ADR 0018): it goes on now,
                    // Immich only at its end.
                    self.start_encrypt(zeroize::Zeroizing::new(pw.to_string()));
                } else {
                    start_unpack();
                    if archive_set_up() {
                        // Opens the archive with the key from the index;
                        // Immich follows (the archive unit wants it; T14).
                        systemctl(&["start", "--no-block", "alp-live-archive.service"]);
                        systemctl(&["start", "--no-block", immich::UNIT]);
                    }
                }
                self.main_password_typed(&pw);
                // Forget any TPM slot an earlier version sealed (a few seconds).
                std::thread::spawn(move || index::tpm_refresh(&pw));
                Ok(self.sign_in(Response::json(200, &json!({}))))
            }
            Err(e) => {
                if e.key == "password.wrong" {
                    lock(&self.tries).failed();
                }
                Err(e)
            }
        }
    }

    pub fn handle(self: &Arc<Self>, req: &Request) -> Response {
        let Some(route) = req.path.strip_prefix(PREFIX) else {
            return Response::error(404, "request.not_found", "Not found.");
        };
        let get = req.method == "GET" || req.method == "HEAD";
        let post = req.method == "POST";
        // Asked by the gallery proxy, never by a page; it must not count as
        // use of the console (no keep-alive from the gallery frame).
        if route == "gallery/gate" {
            return self.gallery_gate(req, get);
        }
        // How much a search in the gallery can find: numbers only.
        if route == "gallery/search" {
            return if get && self.console_open(req, false) && index::is_open() {
                Response::json(200, &live_ml::Ml::live().gallery_json(self.rating()))
            } else {
                Response::json(401, &json!({}))
            };
        }
        if route == "phone/login" {
            return self.phone_login(req, post);
        }
        if route == "phone/sent" {
            return if get {
                live_files::sent(req)
            } else {
                Response::json(405, &json!({}))
            };
        }
        if route == "gallery/trash" {
            return if req.method == "DELETE" {
                self.gallery_trash(req)
            } else {
                Response::json(405, &json!({}))
            };
        }
        let free = free_route(route);
        // The page of the file manager asks these by itself, again and again:
        // no use of the console, or it would never lock.
        let by_itself = matches!(route, "file-manager/list" | "file-manager/state");
        if !free && !self.console_open(req, !by_itself) {
            return err(&Fail::new("console.locked", "Sign in first."));
        }
        let r: Result<Response, Fail> = match route {
            "state" if get => self.state_answer(self.console_open(req, false)),
            "console/signin" if post => self.signin(req),
            "console/lock" if post => body(req).map(|_| {
                *lock(&self.console) = Console::default();
                lock(&self.confirms).clear();
                // Nobody looks into the Secret folder any more; what is
                // being copied into it goes to its end first.
                secret::lock(false);
                // The Terminal ends with the console (plan rule 5), and
                // so does the maintenance terminal (ADR 0043).
                live_terminal::stop();
                live_admin_shell::stop("screen locked");
                live_user_shell::stop();
                live_fileman::stop();
                // The face pictures the page may ask for end with it too.
                live_faces::Faces::live().forget_review();
                // Words shown on the screen are wiped there; the code
                // they belong to must not be confirmed by someone else.
                self.recovery_locked();
                Response::json(200, &json!({}))
            }),
            "console/tty2" if post => body(req).and_then(|_| show_maintenance_login()),
            "terminal/start" if post && live_terminal::available() => self.terminal_start(req),
            "admin-shell/start" if post => self.admin_shell_start(req),
            "user-shell/start" if post && live_user_shell::available() => {
                self.user_shell_start(req)
            }
            "file-manager/list" if post && live_fileman::available() => {
                body(req).map(|_| Response::json(200, &live_fileman::list_json()))
            }
            "file-manager/state" if get && live_fileman::available() => Ok(Response::json(
                200,
                &json!({"file_manager": live_fileman::state_json()}),
            )),
            "file-manager/start" if post && live_fileman::available() => {
                self.file_manager_start(req)
            }
            "file-manager/stop" if post && live_fileman::available() => body(req).map(|_| {
                live_fileman::stop();
                Response::json(200, &json!({}))
            }),
            "user-shell/stop" if post && live_user_shell::available() => body(req).map(|_| {
                live_user_shell::stop();
                Response::json(200, &json!({}))
            }),
            "admin-shell/stop" if post => body(req).map(|_| {
                live_admin_shell::stop("stopped from the screen");
                Response::json(200, &json!({}))
            }),
            "tunnel" if post && live_tunnel::available() => self.tunnel_set(req),
            "tunnel/check" if post && live_tunnel::available() => self.tunnel_check(req),
            "terminal/stop" if post && live_terminal::available() => body(req).map(|_| {
                live_terminal::stop();
                Response::json(200, &json!({}))
            }),
            "console/activity" if post => body(req).map(|_| {
                Response::json(
                    200,
                    &json!({"idle_lock_seconds": self.idle_lock().as_secs()}),
                )
            }),
            // T09: setup finished or left; kept on the stick so a restart
            // does not start setup again.
            "setup/finish" if post => body(req).and_then(|_| {
                if words_owed(&self.archive_state()) {
                    return Err(Fail::new(
                        "recovery.first",
                        "Write down your recovery words first.",
                    ));
                }
                archive::set_setup_done().map_err(|e| Fail::new("internal", e))?;
                Ok(Response::json(200, &json!({})))
            }),
            "setup/progress" if post => body(req).and_then(|b| setup_progress(&b)),
            "recovery/create" if post => self.need_open().and_then(|()| self.recovery_create(req)),
            "recovery/commit" if post => self.need_open().and_then(|()| self.recovery_commit(req)),
            // `discard` is the Live UI developer's name for it (docs/plans/live-ui-0.2.4.md).
            "recovery/cancel" | "recovery/discard" if post => {
                body(req).map(|_| self.recovery_cancel())
            }
            "recovery/check" if post => self.need_open().and_then(|()| self.recovery_check(req)),
            "archive/encrypt" if post => self.archive_encrypt(req),
            "archive/recover" if post => self.need_open().and_then(|()| self.archive_recover(req)),
            "gallery/delete" if post => self
                .need_open()
                .and_then(|()| self.not_critical())
                .and_then(|()| self.gallery(req, false)),
            "gallery/trash/count" if get => self.need_open().and_then(|()| {
                let n = immich::trash_count()?;
                Ok(Response::json(200, &json!({"count": n})))
            }),
            "gallery/trash/empty" if post => self
                .need_open()
                .and_then(|()| self.not_critical())
                .and_then(|()| self.gallery(req, true)),
            // The recycle bin in Files (demo 0.38): what is in it, and Restore.
            "gallery/trash/list" if get => self.need_open().and_then(|()| {
                let items = immich::trash_list()?;
                Ok(Response::json(
                    200,
                    &json!({"items": items, "days": immich::TRASH_DAYS}),
                ))
            }),
            "gallery/trash/restore" if post => self
                .need_open()
                .and_then(|()| self.not_critical())
                .and_then(|()| self.restore(req)),
            "wifi/networks" if get => self.networks(),
            "wifi/connect" if post => self.wifi_connect(req),
            "network/settings" if get => self.net_settings(),
            "network/settings" if post => self.net_apply(req),
            "network/settings/keep" if post => self.net_keep(req),
            "network/settings/revert" if post => self.net_revert(req),
            "drivers/install" if post => self.driver(req, true),
            "drivers/remove" if post => self.driver(req, false),
            p if post && p.starts_with("gpu/") => self.card_route(p, req),
            // A reset erasing the stick, or the restart after it: a new
            // setup or install would race the erase or be cut by the
            // restart (review S1).
            "password/setup" | "install/start" if post && self.resetting() => Err(reset_running()),
            p if post && INSTALL_TARGET.contains(&p) && self.resetting() => Err(reset_running()),
            "password/setup" if post => self.password_setup(req),
            "unlock" if post => self.unlock(req),
            // The Where page asks for this list right after the password
            // is typed and before it is sent (0.2.87 order: password, the
            // photos' disk, then encrypt or keep open), so in "setup" it
            // answers like the install disk list (laptop report 0.2.88:
            // "type your password first" on the disk step, and a USB disk
            // that never showed). Read-only; `archive/create` still needs
            // the password.
            "archive/candidates" if get => self.need_install().and_then(|()| {
                // Looking mounts the disks read-only: never while one is
                // being written.
                if Job::running(&lock(&self.archive_job)) {
                    return Err(Fail::new("archive.busy", "The archive is being created."));
                }
                Ok(Response::json(200, &candidates()))
            }),
            "archive/create" if post => self.need_open().and_then(|()| self.archive_create(req)),
            "archive/create-pool" if post => self
                .need_open()
                .and_then(|()| self.archive_create_pool(req)),
            "archive/name" if post => self.need_open().and_then(|()| self.archive_name(req)),
            // "Check all files for damage" (demo 0.28 Backup Disk).
            "archive/check" if post => self
                .need_open()
                .and_then(|()| body(req))
                // The watch begins it at once; nothing is looked at here.
                .and_then(|_| poolcheck::ask())
                .map(|()| Response::json(202, &json!({}))),
            "archive/check/stop" if post => self.need_open().map(|()| {
                poolcheck::ask_stop();
                Response::json(200, &json!({}))
            }),
            "archive/reopen-pool" if post => self
                .need_open()
                .and_then(|()| self.archive_reopen_pool(req)),
            "archive/reopen-pool/cancel" if post => self
                .need_open()
                .and_then(|()| body(req))
                .and_then(|_| self.archive_reopen_cancel()),
            // A secret is only tried before this system has a password or an
            // archive; without one it only says which disks belong together.
            "archive/test-old" if post => self
                .need_stick_setup()
                .or_else(|e| self.need_stick_without_archive().map_err(|_| e))
                .or_else(|e| match body(req) {
                    Ok(b) if b.get("words").is_none() && b.get("password").is_none() => {
                        self.need_open()
                    }
                    _ => Err(e),
                })
                .and_then(|()| self.archive_test_old(req)),
            "disks" if get => Ok(Response::json(200, &disks::list_json())),
            "events" if get => Ok(Response::json(200, &events::recent_json())),
            // The system's own log, to read on the screen (owner, 2026-12-25).
            "log/system" if get => system_log(req),
            // The same with the diagnosis, as a file on the disk `media`, or
            // without one on ALP-OS's own report drive.
            "report/save" if post => body(req).and_then(|b| {
                if b.get("media").is_some() {
                    let zone = lock(&self.prefs).time_zone.clone();
                    return live_media::report_save(&b, zone.as_deref());
                }
                alp_live::live::report_save()
                    .map(|file| Response::json(200, &json!({ "file": file })))
                    .map_err(|e| log_fail(&e))
            }),
            // "Save log to USB": the screen's messages as a text file.
            "log/save" if post => body(req).and_then(|b| {
                let zone = lock(&self.prefs).time_zone.clone();
                // Every error that has a status of its own.
                let known = |k: &str| status_for(k) != 400;
                live_media::log_save(&b, &known, zone.as_deref())
            }),
            "disks/eject" if post => self.disks_eject(req),
            "prefs" if post => self.prefs_set(req),
            "settings/earlier" if post => self.settings_earlier(req),
            "clock/sync" if post => body(req).and_then(|_| {
                clock::sync_now().map_err(|e| {
                    eprintln!("alpd: clock: {e}");
                    Fail::new(
                        "clock.sync",
                        "The time service could not be asked. Please try again.",
                    )
                })?;
                Ok(Response::json(202, &json!({"clock": clock_json()})))
            }),
            "clock/base" if post => self.clock_base(req),
            "clock/hand" if post => self.clock_by_hand(req),
            // UX strategy 0.2.89: the way out of a gallery that did not start.
            "gallery/restart" if post && index::encrypting() => Err(Fail::new(
                "encrypt.running",
                "The archive is being encrypted. The photo service starts by itself when that is done.",
            )),
            "gallery/restart" if post => {
                // A loader that failed or never finished is restarted with
                // the unpack unit (it brings the photo service along,
                // PartOf=); otherwise only the photo service. Failed marks
                // are cleared first so nothing stays "failed".
                let loader_done = immich::load_now().is_some_and(|l| l.state == "done");
                systemctl(&["reset-failed", immich::UNIT, immich::IMAGES_UNIT]);
                let unit = if loader_done {
                    immich::UNIT
                } else {
                    immich::IMAGES_UNIT
                };
                if !systemctl_ok(&["restart", "--no-block", unit]) {
                    eprintln!("alpd: gallery restart: systemctl restart {unit} was refused");
                }
                {
                    let mut c = lock(&self.immich);
                    c.starting_since = None;
                    c.look_again();
                }
                eprintln!("alpd: gallery restart asked on the console");
                Ok(Response::json(202, &json!({})))
            }
            // Feature restore_ask (ADR 0025): `{"restore": true|false}`.
            "gallery/restore" if post => body(req)
                .and_then(|b| {
                    b["restore"].as_bool().ok_or_else(|| {
                        Fail::new("request.json", "\"restore\" must be true or false.")
                    })
                })
                .and_then(immich_restore::answer)
                .map(|()| {
                    // The next state says "bringing back" (or starts empty) at once.
                    lock(&self.immich).look_again();
                    Response::json(200, &json!({}))
                }),
            "update/check" if post => body(req).and_then(|_| self.update_check()),
            "update/apply" if post => self.update_apply(req),
            "display/modes" if get => self.display_modes(),
            "display/mode" if post => self.display_mode(req),
            "display/mode/keep" if post => self.display_keep(req),
            "display/mode/revert" if post => self.display_revert(req),
            "display/brightness" if post => self.brightness_set(req),
            "keyboard" if get => self.keyboard_choices(),
            "keyboard" if post => self.keyboard_set(req),
            "keyboard/keep" if post => self.keyboard_keep(req),
            "keyboard/revert" if post => self.keyboard_revert(req),
            "keyboard/next" if post => self.keyboard_next(req),
            "network/speed" if post => self.speed_test(req),
            "sound" if post => self.sound_set(req),
            "sound/test" if post => self.sound_test(req),
            "disks/rename" if post => self.need_open().and_then(|()| self.disks_rename(req)),
            "disks/check" if post => self.disks_check(req),
            "disks/prepare" if post => self.need_open().and_then(|()| self.disks_prepare(req)),
            "disks/format/estimate" if post => self
                .need_open()
                .and_then(|()| self.disks_format_estimate(req)),
            "disks/format" if post => self.need_open().and_then(|()| self.disks_format(req)),
            // A second disk for the archive (ADR 0058, live_api_disk_add.rs).
            "archive/disk/add" if get => self.need_open().and_then(|()| self.disk_add_look()),
            "archive/disk/add/check" if post => {
                self.need_open().and_then(|()| self.disk_add_check(req))
            }
            "archive/disk/add" if post => self.need_open().and_then(|()| self.disk_add(req)),
            "archive/disk/add/retry" if post => self.need_open().and_then(|()| disk_add::retry()),
            "archive/disk/add/leave" if post => {
                self.need_open().and_then(|()| self.disk_add_leave(req))
            }
            "archive/disk/alone" if post => self.need_open().and_then(|()| self.disk_alone(req)),
            // Installing from the start stick (0.2.8): signed in, or first start
            // before a password (`need_install`); the
            // installer program checks the disks again before writing.
            // Not while an install runs: listing looks inside partitions
            // (read-only mounts) and could hold one the installer is
            // writing (ADR 0064).
            "install/disks" if get => self
                .need_install()
                .and_then(|()| {
                    if live_install::running() {
                        Err(Fail::new(
                            "install.busy",
                            "ALP-OS is being installed. Please wait until it is done.",
                        ))
                    } else {
                        live_install::disks()
                    }
                })
                .map(|v| Response::json(200, &v)),
            "install/plan" if post => self
                .need_install()
                .and_then(|()| {
                    if live_install::running() {
                        return Err(Fail::new(
                            "install.busy",
                            "ALP-OS is being installed. Please wait until it is done.",
                        ));
                    }
                    body(req)
                })
                .and_then(|b| live_install::plan(&b))
                .map(|v| Response::json(200, &v)),
            "install/start" if post => self
                .need_install()
                .and_then(|()| body(req))
                .and_then(|b| {
                    // ADR 0032: the first start erases only after the
                    // password is set (the plan may be shown before).
                    live_install::password_first(
                        &b,
                        self.require_index && index::lock_state() == "setup",
                    )?;
                    new_name(&b, "archive_name")?;
                    self.free_to_keep(&b)?;
                    Ok(b)
                })
                .and_then(|b| {
                    // Held until the install runs (see `update_start`).
                    let u = lock(&self.update);
                    u.free()?;
                    let v = live_install::start(&b)?;
                    // On this system's own storage: carried to the
                    // installed one with the settings (target.rs).
                    keep_new_name(&b);
                    Ok(v)
                })
                .map(|v| Response::json(202, &json!({"install": v}))),
            // Setup v3 (ADR 0034): the installed disks' archive, prepared
            // from the stick before the restart (live_target.rs).
            // Every one of them only while this stick is still in setup
            // (INSTALL_TARGET, review blocker 2).
            p if post && INSTALL_TARGET.contains(&p) => self
                .need_stick_setup()
                .and_then(|()| self.install_target(p, req)),
            // Stage F Files (feature media_files): read only (live_media.rs).
            "media/open" if post => body(req).and_then(|b| live_media::open(&b)),
            "media/list" if post => body(req).and_then(|b| live_media::list(&b)),
            // GET only: a HEAD answer would carry the body (review N2).
            "media/file" if req.method == "GET" => live_media::file(req),
            "media/eject" if post => body(req).and_then(|b| live_media::eject(&b)),
            // The archive's own files (demo 0.28 Files), read only.
            "files/list" if post => self
                .need_open()
                .and_then(|()| body(req))
                .and_then(|b| live_files::list(&b)),
            "files/view" if req.method == "GET" => {
                self.need_open().and_then(|()| live_files::view(req))
            }
            // A video in byte ranges, and what the gallery knows of a file,
            // for the large preview (demo 0.35).
            "files/play" if req.method == "GET" => {
                self.need_open().and_then(|()| live_files::play(req))
            }
            "files/info" if req.method == "GET" => {
                self.need_open().and_then(|()| live_files::info(req))
            }
            // Where a photo stands, and its tags (demo 0.42).
            "files/place" if post => self
                .need_open()
                .and_then(|()| body(req))
                .and_then(|b| live_files::move_to(&b)),
            "files/tag" if post => self
                .need_open()
                .and_then(|()| body(req))
                .and_then(|b| live_files::tag(&b)),
            "files/undo" if post => self
                .need_open()
                .and_then(|()| body(req))
                .and_then(|b| live_files::undo(&b)),
            // The person's own photos behind Home (demo 0.28 Display).
            "home/background" if post => self
                .need_open()
                .and_then(|()| body(req))
                .and_then(|b| live_wall::set(&b)),
            "home/background/photo" if req.method == "GET" => {
                self.need_open().and_then(|()| live_wall::photo(req))
            }
            // Export (demo 0.28): copy what a search finds to a disk.
            "files/export/find" if post => self
                .need_open()
                .and_then(|()| body(req))
                .and_then(|b| live_files::export_find(&b)),
            "files/export/start" if post => self
                .need_open()
                .and_then(|()| {
                    if self.archive_busy() {
                        return Err(Fail::new("archive.busy", "The archive is busy."));
                    }
                    body(req)
                })
                .and_then(|b| live_files::export_start(&b)),
            "files/export/stop" if post => {
                export::ask_stop();
                Ok(Response::json(200, &json!({})))
            }
            "secret/view" if get => self.secret_route(route, req),
            "secret/create"
            | "secret/unlock"
            | "secret/password"
            | "secret/lock"
            | "secret/delete/confirm"
            | "secret/delete"
            | "secret/list"
            | "secret/find"
            | "secret/remove"
            | "secret/out"
            | "secret/move"
            | "secret/move/find"
            | "secret/move/go-on"
            | "secret/move/stop"
            | "secret/returned/delete"
                if post =>
            {
                self.secret_route(route, req)
            }
            // Import (ADR 0051): look through a disk, then copy.
            "media/import/look" if post => self.import_look(req),
            "media/import/start" if post => self.import_start(req),
            // The picker: single files of what the look found.
            "media/import/list" if post => self
                .import_way()
                .and_then(|way| live_files::import_list(way.as_ref(), &*body(req)?)),
            "media/import/sum" if post => self
                .import_way()
                .and_then(|way| live_files::import_sum(way.as_ref(), &*body(req)?)),
            "media/import/stop" if post => {
                importjob::ask_stop();
                Ok(Response::json(200, &json!({})))
            }
            "password/check" if post => password_field(req)
                .and_then(|pw| self.check_password(&pw))
                .map(|()| Response::json(200, &json!({}))),
            "password/change" if get => self.password_change_ask(),
            "password/change" if post => self.password_change(req),
            "reset/confirm" if post => self.reset_confirm(req),
            "reset" if post => self.reset(req),
            "archive/cancel" if post => self
                .need_open()
                .and_then(|()| body(req))
                .and_then(|_| self.archive_cancel()),
            "phone/pair" if post => self.need_open().and_then(|()| self.pair(req)),
            // Connection check (0.2.5 field report): what a phone meets on
            // each address, live, for the screen and for support.
            "phone/connection" if get => Ok(Response::json(200, &connection_check())),
            // People in photos (ADR 0052; docs/plans/0.3-faces-screens.md):
            // signed in (not in `free`), with the index open.
            // Smart search (ADR 0056; docs/plans/0.3-smart-search.md):
            // signed in (not in `free`), with the index open.
            p if p.starts_with("ml/") => self.need_open().and_then(|()| {
                self.card_sync();
                live_ml::Ml::live().handle(
                    &p["ml/".len()..],
                    req,
                    self.rating(),
                    live_ml::memory(),
                    live_ml::available(),
                )
            }),
            p if p.starts_with("faces/") => self.need_open().and_then(|()| {
                // Turning off and removing a person: the password and
                // its back-off, as for deleting photos.
                live_faces::Faces::live()
                    .handle(&p["faces/".len()..], req, |pw| self.check_password(pw))
            }),
            "pair/v1/request" if post => body(req).and_then(|b| {
                let (id, code) = lock(&self.pairing).request(&b)?;
                Ok(Response::json(200, &json!({"id": id, "code": code})))
            }),
            "pair/v1/status" if post => body(req).map(|b| {
                let id = b["id"].as_str().unwrap_or("");
                let mut v = lock(&self.pairing).status(id);
                if v["state"] == "approved" {
                    let pw = lock(&self.pairing)
                        .password_of_request(id)
                        .filter(|_| immich::family_ready());
                    let gallery = lock(&self.immich).state.clone();
                    approved_extras(&mut v, &gallery, pw.as_ref().map(|p| p.as_str()));
                }
                Response::json(200, &v)
            }),
            "pair/open" if post => self.need_open().and_then(|()| body(req)).and_then(|_| {
                self.may_pair()?;
                let addrs = qr_addresses(&live::addresses(&live::ports()))?;
                // Never a QR the phone cannot use (0.2.5 field report): nginx
                // must already send a certificate naming every address in it.
                immich::certificate_for(&addrs)
                    .map_err(|e| Fail::new("pair.certificate_not_served", e.message))?;
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                let uri = lock(&self.pairing).open(&addrs, &phone_name(), now)?;
                Ok(Response::json(
                    200,
                    &json!({
                        "uri": uri, "qr_svg": qr::svg(&uri),
                        "expires_in": pairing::WINDOW.as_secs(),
                    }),
                ))
            }),
            "pair/close" if post => body(req).map(|_| {
                lock(&self.pairing).close();
                Response::json(200, &json!({}))
            }),
            "pair/approve" if post => self.need_open().and_then(|()| body(req)).and_then(|b| {
                let id = field(&b, "id")?.as_str().unwrap_or_default().to_string();
                let d = lock(&self.pairing).approve(&id, &live::now_rfc3339())?;
                systemctl(&["try-reload-or-restart", "nginx.service"]);
                Ok(Response::json(200, &json!({"device": d.json()})))
            }),
            "pair/reject" if post => body(req).and_then(|b| {
                let id = field(&b, "id")?.as_str().unwrap_or_default().to_string();
                lock(&self.pairing).reject(&id)?;
                Ok(Response::json(200, &json!({})))
            }),
            "pair/revoke" if post => self.need_open().and_then(|()| body(req)).and_then(|b| {
                let serial = field(&b, "serial")?
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                let told = pairing::revoke(&serial, &live::now_rfc3339())?;
                // Its photo-service sign-ins go too (ADR 0033 §17).
                phonelogin::phone_removed();
                immich::sign_out_pairing(&serial);
                lock(&self.immich).look_again();
                told?;
                Ok(Response::json(200, &json!({})))
            }),
            "pair/strict" if post => self.need_open().and_then(|()| body(req)).and_then(|b| {
                pairing::set_strict(b["on"].as_bool().unwrap_or(false))?;
                Ok(Response::json(200, &json!({})))
            }),
            "phone/devices/remove" if post => {
                self.need_open().and_then(|()| body(req)).and_then(|b| {
                    let id = field(&b, "id")?.as_str().unwrap_or_default().to_string();
                    // Before its sign-in ends, so that it cannot come back in
                    // between with the password it used.
                    phonelogin::phone_removed();
                    immich::remove_device(&id)?;
                    phonelogin::phone_removed();
                    lock(&self.immich).look_again();
                    Ok(Response::json(200, &json!({})))
                })
            }
            "phone/reset" if post => Err(Fail::new(
                "phone.reset_gone",
                "Every phone has its own password now.",
            )),
            "archive/forget" if post => self.need_open().and_then(|()| body(req)).and_then(|_| {
                if Job::running(&lock(&self.archive_job)) {
                    return Err(Fail::new("archive.busy", "The archive is being created."));
                }
                archive::forget(&live::now_rfc3339()).map_err(|e| {
                    Fail::new(
                        "archive.forget",
                        format!("ALP-OS cannot choose again now: {e}."),
                    )
                })?;
                *lock(&self.archive_job) = None;
                Ok(Response::json(200, &json!({})))
            }),
            "chain/create" if post => self
                .need_open()
                .and_then(|()| body(req).and_then(|_| self.chain_create())),
            "chain/code" if get => self
                .need_open()
                .and_then(|()| self.chain.code())
                .map(|c| Response::json(200, &code_json(&c))),
            "chain/join" if post => self.need_open().and_then(|()| self.chain_join(req)),
            "chain/leave" if post => self
                .need_open()
                .and_then(|()| body(req))
                .and_then(|_| self.chain.leave())
                .map(|()| Response::json(200, &json!({}))),
            "power/off" if post => match self.power_refusal() {
                Some(f) => Err(f),
                None => self.power_off(req),
            },
            "state"
            | "password/setup"
            | "unlock"
            | "wifi/networks"
            | "wifi/connect"
            | "drivers/install"
            | "drivers/remove"
            | "gpu/install"
            | "gpu/remove"
            | "gpu/not-now"
            | "gpu/use"
            | "gpu/retry"
            | "gpu/picture-ok"
            | "archive/candidates"
            | "archive/create"
            | "archive/create-pool"
            | "archive/name"
            | "archive/check"
            | "archive/check/stop"
            | "archive/reopen-pool"
            | "archive/reopen-pool/cancel"
            | "archive/test-old"
            | "disks"
            | "events"
            | "log/save"
            | "log/system"
            | "report/save"
            | "disks/eject"
            | "prefs"
            | "settings/earlier"
            | "clock/sync"
            | "clock/base"
            | "clock/hand"
            | "update/check"
            | "update/apply"
            | "display/modes"
            | "display/mode"
            | "display/mode/keep"
            | "display/mode/revert"
            | "display/brightness"
            | "keyboard"
            | "keyboard/keep"
            | "keyboard/revert"
            | "keyboard/next"
            | "network/speed"
            | "sound"
            | "sound/test"
            | "disks/check"
            | "disks/rename"
            | "disks/prepare"
            | "archive/disk/add"
            | "archive/disk/add/check"
            | "archive/disk/add/retry"
            | "archive/disk/add/leave"
            | "archive/disk/alone"
            | "disks/format/estimate"
            | "disks/format"
            | "install/disks"
            | "install/plan"
            | "install/start"
            | "install/prepare"
            | "install/words"
            | "install/words/commit"
            | "install/finish"
            | "media/open"
            | "media/list"
            | "media/file"
            | "media/eject"
            | "files/list"
            | "files/view"
            | "files/play"
            | "files/info"
            | "files/place"
            | "files/tag"
            | "files/undo"
            | "home/background"
            | "home/background/photo"
            | "files/export/find"
            | "files/export/start"
            | "files/export/stop"
            | "secret/view"
            | "secret/create"
            | "secret/unlock"
            | "secret/password"
            | "secret/lock"
            | "secret/delete/confirm"
            | "secret/delete"
            | "secret/list"
            | "secret/find"
            | "secret/remove"
            | "secret/out"
            | "secret/move"
            | "secret/move/find"
            | "secret/move/go-on"
            | "secret/move/stop"
            | "secret/returned/delete"
            | "media/import/look"
            | "media/import/start"
            | "media/import/list"
            | "media/import/sum"
            | "media/import/stop"
            | "archive/cancel"
            | "password/check"
            | "password/change"
            | "reset"
            | "reset/confirm"
            | "phone/pair"
            | "phone/connection"
            | "phone/devices/remove"
            | "pair/v1/request"
            | "pair/v1/status"
            | "pair/open"
            | "pair/close"
            | "pair/approve"
            | "pair/reject"
            | "pair/revoke"
            | "pair/strict"
            | "phone/reset"
            | "archive/forget"
            | "chain/create"
            | "chain/code"
            | "chain/join"
            | "chain/leave"
            | "power/off"
            | "console/signin"
            | "console/lock"
            | "console/tty2"
            | "console/activity"
            | "setup/finish"
            | "setup/progress"
            | "recovery/create"
            | "recovery/commit"
            | "recovery/cancel"
            | "recovery/discard"
            | "recovery/check"
            | "archive/encrypt"
            | "archive/recover"
            | "gallery/delete"
            | "gallery/restart"
            | "gallery/trash/empty"
            | "gallery/trash/list"
            | "gallery/trash/restore" => {
                return Response::error(405, "request.method", "Not allowed here.");
            }
            "terminal/start" | "terminal/stop" if live_terminal::available() => {
                return Response::error(405, "request.method", "Not allowed here.");
            }
            "admin-shell/start" | "admin-shell/stop" => {
                return Response::error(405, "request.method", "Not allowed here.");
            }
            "user-shell/start" | "user-shell/stop" if live_user_shell::available() => {
                return Response::error(405, "request.method", "Not allowed here.");
            }
            "file-manager/list" | "file-manager/state" | "file-manager/start"
            | "file-manager/stop"
                if live_fileman::available() =>
            {
                return Response::error(405, "request.method", "Not allowed here.");
            }
            "tunnel" if live_tunnel::available() => {
                return Response::error(405, "request.method", "Not allowed here.");
            }
            _ => return Response::error(404, "request.not_found", "Not found."),
        };
        r.unwrap_or_else(|f| err(&f))
    }

    /// `GET state`. The disks and services are asked by the board's thread:
    /// one that hangs costs this request [`STATE_WAIT`] once, and then the
    /// last answer goes out with its age (`stale_seconds`).
    fn state_answer(self: &Arc<Self>, open: bool) -> Result<Response, Fail> {
        let me = Arc::clone(self);
        let c = self.states[usize::from(open)]
            .ask(Duration::ZERO, STATE_WAIT, move || me.whole(open))
            .ok_or_else(|| {
                Fail::new(
                    "state.slow",
                    "ALP-OS is still looking at the disks. Please wait a moment.",
                )
            })?;
        let mut v = self.state_view(&c.value, open);
        if let Some(old) = c.old {
            v["stale_seconds"] = old.as_secs().into();
            self.fresh_secret(&mut v);
        }
        Ok(Response::json(200, &v))
    }

    /// An old answer says that there is no Secret folder while it is being
    /// made or there already, and the page asked to make it again (owner
    /// report 0.3.65). That part is looked up anew; `null`: not known now.
    fn fresh_secret(self: &Arc<Self>, v: &mut Value) {
        // Not for this screen.
        if v["secret"].is_null() {
            return;
        }
        let me = Arc::clone(self);
        let c = self
            .secret_now
            .ask(Duration::ZERO, SECRET_STATE_WAIT, move || {
                let by = me.console_session();
                Whole {
                    v: secret::json(by.as_deref()),
                    by: by.map(zeroize::Zeroizing::new),
                }
            })
            .filter(|c| {
                c.old.is_none()
                    && self.console_session().as_deref() == c.value.by.as_ref().map(|b| b.as_str())
            });
        v["secret"] = c.map_or(Value::Null, |c| c.value.v.clone());
        hide_secret_jobs(v);
    }

    #[cfg(test)]
    fn state(&self, open: bool) -> Value {
        self.state_view(&self.whole(open), open)
    }

    /// Everything of the state that has to be looked up. `open`: also what
    /// only a signed-in screen is told.
    fn whole(&self, open: bool) -> Whole {
        let mut v = self.full_state();
        v["setup"]["place"] = setup_place(&v).into();
        v["system"]["temperature_c"] = temperature_c(Path::new("/sys")).into();
        v["system"]["too_hot"] = crate::live_heat::too_hot().into();
        let by = if open { self.console_session() } else { None };
        if open {
            // External disks for Files (stage F).
            v["media"] = live_media::state();
            v["import"] = importjob::json();
            v["export"] = export::json();
            v["secret"] = secret::json(by.as_deref());
            // What runs in the background (ADR 0061).
            v["work"] = self.work_json(&v["immich"]);
            v["search"] = live_ml::Ml::live().state_json(self.rating());
        } else {
            v["media"] = json!([]);
            for k in ["import", "export", "secret", "work", "search"] {
                v[k] = Value::Null;
            }
        }
        Whole {
            v,
            by: by.map(zeroize::Zeroizing::new),
        }
    }

    /// The state as this screen may see it now.
    fn state_view(&self, w: &Whole, open: bool) -> Value {
        let mut v = w.v.clone();
        if !open {
            // Before the alerts: some name a disk.
            mask_disks(&mut v["archive"]);
        }
        let list = alerts(&v, *lock(&self.archive_health));
        v["status"] = status_of(&list);
        v["alerts"] = Value::Array(list);
        if !open {
            locked_view(&mut v, &lock(&self.prefs).lock_hide);
            // It names the monitor.
            v["sound"] = Value::Null;
            v["speed_test"] = Value::Null;
        }
        // Only for the session it was looked up for, on the screen's socket.
        if crate::console::on_tcp()
            || self.console_session().as_deref() != w.by.as_ref().map(|b| b.as_str())
        {
            v["secret"] = Value::Null;
        }
        hide_secret_jobs(&mut v);
        v
    }

    /// `state.update` (feature `update`, ADR 0026): whether this stick can
    /// take a new version in place, the running version, what the last
    /// check found and the job of a check or of writing.
    fn update_json(&self) -> Value {
        let u = lock(&self.update);
        json!({
            "supported": update_supported(),
            "current": update::running().map(|v| update::display(&v)),
            "checked": u.checked,
            "newer": u.newer.as_ref().map(|n| json!({
                "version": update::display(&n.version),
                "state": n.state.as_str(),
            })),
            "error": u.error.as_ref().map(fail_json),
            "job": u.job.as_ref().map(Job::json),
        })
    }

    /// One update job at a time; nothing while a disk job runs (both write
    /// a lot, and the stick is the slow one).
    fn update_start(&self, id: &'static str, message: &str) -> Result<Job, Fail> {
        // Asked fresh (not the state's 30 second memory): the slots are
        // made when the password is chosen.
        if !update::supported() {
            return Err(update::unsupported());
        }
        if Job::running(&lock(&self.archive_job)) {
            return Err(busy());
        }
        // Asked with the slot held: `install/start` holds it too until its
        // install runs, so never both.
        let mut u = lock(&self.update);
        u.claim(live_install::running(), id, message)
    }

    fn update_end(&self, r: Result<&str, Fail>) {
        let mut u = lock(&self.update);
        if let Some(j) = u.job.as_mut() {
            match &r {
                Ok(message) => {
                    j.state = "done";
                    j.step = "done".into();
                    j.message = (*message).into();
                    j.percent = Some(100);
                }
                Err(e) => {
                    j.state = "failed";
                    j.message.clone_from(&e.message);
                    j.error = Some(e.clone());
                }
            }
        }
        u.error = r.err();
    }

    /// `POST update/check`: ask the update server (in the background; the
    /// result is `state.update`).
    fn update_check(self: &Arc<Self>) -> Result<Response, Fail> {
        let job = self.update_start("update.check", "Looking for a new version…")?;
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            match job::caught(update::check).unwrap_or_else(|| Err(update_fell())) {
                Ok(status) => {
                    {
                        let mut u = lock(&me.update);
                        u.checked = true;
                        u.newer = status.newer;
                    }
                    me.update_end(Ok("Checked."));
                }
                Err(e) => {
                    eprintln!("alpd: update check: {}", e.message);
                    me.update_end(Err(e));
                }
            }
        });
        Ok(Response::json(202, &json!({"job": job.json()})))
    }

    /// `POST update/apply`: download and write the version the last check
    /// found. The running system is not touched; a restart starts the new
    /// version.
    fn update_apply(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        body(req)?;
        let version = match lock(&self.update).newer.as_ref() {
            Some(n) if n.state == update::NewerState::Available => n.version.clone(),
            _ => {
                return Err(Fail::new(
                    "update.none",
                    "There is no new version to install. Look for updates first.",
                ));
            }
        };
        let shown = update::display(&version);
        let job = self.update_start("update.apply", &format!("Downloading version {shown}…"))?;
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let r = job::caught(|| {
                update::apply(&version, &mut |percent| {
                    if let Some(j) = lock(&me.update).job.as_mut() {
                        j.percent = Some(percent);
                        j.moved = Instant::now();
                    }
                })
            });
            match r.unwrap_or_else(|| Err(update_fell())) {
                Ok(()) => {
                    if let Some(n) = lock(&me.update).newer.as_mut() {
                        n.state = update::NewerState::Installed;
                    }
                    me.update_end(Ok("The new version is ready. Restart to use it."));
                }
                Err(e) => {
                    eprintln!("alpd: update apply: {}", e.message);
                    me.update_end(Err(e));
                }
            }
        });
        Ok(Response::json(202, &json!({"job": job.json()})))
    }

    /// `POST clock/base` (feature `clock_base`): `{"local": true}` says the
    /// computer's hardware clock holds local time in the chosen time zone
    /// (a computer that also runs Windows), `false` that it holds UTC. The
    /// system clock is moved to match and the answer is kept on the stick
    /// for the next start. Refused once the network set the clock: then
    /// there is nothing to correct.
    fn clock_base(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let local = field(&b, "local")?
            .as_bool()
            .ok_or_else(|| Fail::new("request.json", "\"local\" must be true or false."))?;
        if clock::synced() {
            return Err(Fail::new(
                "clock.synced",
                "The clock is already set from the internet.",
            ));
        }
        let _write = lock(&PREFS_WRITE);
        let mut next = lock(&self.prefs).clone();
        let zone = next.time_zone.clone();
        if local && zone.is_none() {
            return Err(Fail::new("clock.no_zone", "Choose a time zone first."));
        }
        (self.clock_set)(if local { zone.as_deref() } else { None }).map_err(|e| {
            eprintln!("alpd: clock: {e}");
            Fail::new(
                "clock.not_set",
                "The clock could not be changed. Please try again.",
            )
        })?;
        next.clock_local = local;
        next.clock_hand = None;
        self.clock_kept(next)
    }

    /// `POST clock/hand` (feature `clock_hand`): `{"at": seconds}` is the
    /// time now, set by hand; the time service stops. `{"at": null}`: the
    /// internet sets the clock again. A time far from the last one known is
    /// refused (`clock.far`) until `"sure": true` says that it was asked.
    fn clock_by_hand(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let at =
            match field(&b, "at")? {
                Value::Null => None,
                v => Some(v.as_u64().ok_or_else(|| {
                    Fail::new("request.json", "\"at\" must be a number of seconds.")
                })?),
            };
        let sure = b["sure"] == json!(true);
        let _write = lock(&PREFS_WRITE);
        let mut next = lock(&self.prefs).clone();
        next.clock_hand = (self.clock_hand)(at, sure).map_err(|e| match e {
            clock::NotSet::Far => Fail::new(
                "clock.far",
                "This time is far from the last one that was known.",
            ),
            clock::NotSet::Failed(e) => {
                eprintln!("alpd: clock: {e}");
                Fail::new(
                    "clock.not_set",
                    "The clock could not be changed. Please try again.",
                )
            }
        })?;
        next.clock_local = false;
        self.clock_kept(next)
    }

    /// The internet set the clock: a time set by hand before is not added to
    /// the hardware clock at a later start without a network.
    fn clock_confirmed(&self, synced: bool) {
        if !synced || lock(&self.prefs).clock_hand.is_none() {
            return;
        }
        let _write = lock(&PREFS_WRITE);
        let mut next = lock(&self.prefs).clone();
        next.clock_hand = None;
        if let Err(e) = self.clock_kept(next) {
            eprintln!("alpd: clock: {}", e.message);
        }
    }

    /// The clock is set: what the next start does with it is kept.
    fn clock_kept(&self, next: prefs::Prefs) -> Result<Response, Fail> {
        if self.require_index && archive::state_ready().is_err() {
            // The clock is right for now; only the answer is not kept.
            eprintln!("alpd: clock: answer not kept (the stick's storage is not ready)");
        } else if let Err(e) = next.save_to(&self.prefs_file) {
            // The clock is right for now, but the next start would not know
            // the answer (audit K002-07).
            eprintln!("alpd: prefs not saved: {e}");
            return Err(Fail::new(
                "internal",
                "The setting was not saved. Please try again.",
            ));
        }
        *lock(&self.prefs) = next;
        let prefs = self.prefs_here(&self.front()).json();
        Ok(Response::json(
            200,
            &json!({"clock": clock_json(), "prefs": prefs}),
        ))
    }

    /// The screen in front, at the resolution that was chosen for it.
    fn front(&self) -> display::Front {
        let set = lock(&self.mode_now).clone();
        let kept = || lock(&self.prefs).mode.clone().map(|(m, s)| (m, Some(s)));
        display::Front::now(set.or_else(kept))
    }

    /// The settings with the scale of the screen in front.
    fn prefs_here(&self, front: &display::Front) -> prefs::Prefs {
        let mut p = lock(&self.prefs).clone();
        p.on_screen(&front.key());
        p
    }

    /// `POST prefs` (T56): any subset of the known settings; answers the
    /// whole set. Kept on the stick, so it needs the stick's own storage.
    fn prefs_set(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        // Before the write lock: `display_keep` takes the two the other way.
        let screen = self.front().key();
        let write = lock(&PREFS_WRITE);
        let mut next = lock(&self.prefs).clone();
        next.on_screen(&screen);
        next.apply(&b).map_err(|m| Fail::new("prefs.invalid", m))?;
        if b.get("ui_scale").is_some() {
            next.keep_scale(&screen);
        }
        if self.require_index {
            archive::state_ready().map_err(|e| {
                Fail::new(
                    "state.not_ready",
                    format!("The setting was not saved: {e}."),
                )
            })?;
        }
        next.save_to(&self.prefs_file).map_err(|e| {
            eprintln!("alpd: prefs not saved: {e}");
            Fail::new("internal", "The setting was not saved. Please try again.")
        })?;
        alp_live::scroll::apply(next.natural_scrolling);
        let answer = next.json();
        *lock(&self.prefs) = next;
        drop(write);
        if b.get("reboot_schedule").is_some() || b.get("time_zone").is_some() {
            self.apply_reboot_schedule();
        }
        Ok(Response::json(200, &json!({"prefs": answer})))
    }

    /// The first screen as `wlr-randr` lists it.
    fn display_output(&self) -> Result<display::Output, Fail> {
        let unavailable = |e: String| {
            eprintln!("alpd: screen modes: {e}");
            Fail::new(
                "display.unavailable",
                "The screen settings cannot be read right now. Please try again in a moment.",
            )
        };
        let text = (self.randr)(&[]).map_err(unavailable)?;
        display::parse_outputs(&text)
            .map_err(|e| unavailable(e.to_string()))?
            .into_iter()
            .next()
            .ok_or_else(|| unavailable("no screen listed".into()))
    }

    fn display_set(&self, output: &str, m: prefs::Mode) -> Result<(), Fail> {
        (self.randr)(&display::set_args(output, m)).map_err(|e| {
            eprintln!("alpd: screen mode not set: {e}");
            Fail::new("display.failed", "The screen did not take this setting.")
        })?;
        let screen = display::screen().and_then(|s| s.edid).map(|e| e.identity);
        *lock(&self.mode_now) = Some((m, screen));
        Ok(())
    }

    /// `GET display/modes`.
    fn display_modes(&self) -> Result<Response, Fail> {
        let o = self.display_output()?;
        Ok(Response::json(200, &display::modes_json(&o)))
    }

    /// `POST display/mode {id}`: switch, and switch back by itself after
    /// [`Live::revert_after`] unless `display/mode/keep` comes first. The
    /// way back is written to a marker first, so an alpd restart in the
    /// window still goes back (review N-T56-1).
    fn display_mode(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let id = field(&b, "id")?
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| Fail::new("request.json", "\"id\" must be a number from the list."))?;
        let mut pending = lock(&self.display_pending);
        if pending.is_some() {
            return Err(Fail::new(
                "display.busy",
                "Another screen setting is waiting for your answer.",
            ));
        }
        let o = self.display_output()?;
        // The number is a place in the list: with another screen plugged in
        // meanwhile it may stand for another size (audit K002-06).
        let meant = |m: &display::Listed| {
            let same = |k: &str, v: u32| b.get(k).is_none_or(|w| w.as_u64() == Some(v.into()));
            same("width", m.mode.width) && same("height", m.mode.height)
        };
        let new = o.modes.get(id).filter(|m| meant(m)).ok_or_else(|| {
            Fail::new(
                "display.not_found",
                "This screen setting is no longer offered.",
            )
        })?;
        let back = o
            .modes
            .iter()
            .find(|m| m.current)
            .or_else(|| o.modes.iter().find(|m| m.preferred))
            .ok_or_else(|| {
                Fail::new(
                    "display.unavailable",
                    "The screen's current setting is unknown.",
                )
            })?
            .mode;
        if self.require_index {
            std::fs::write(display::PENDING, display::pending_line(&o.name, back)).map_err(
                |e| {
                    eprintln!("alpd: screen pending marker: {e}");
                    Fail::new(
                        "internal",
                        "The screen setting was not changed. Please try again.",
                    )
                },
            )?;
        }
        if let Err(e) = self.display_set(&o.name, new.mode) {
            if self.require_index {
                let _ = std::fs::remove_file(display::PENDING);
            }
            return Err(e);
        }
        let serial = DISPLAY_SERIAL.fetch_add(1, Ordering::SeqCst);
        *pending = Some(DisplayPending {
            serial,
            output: o.name,
            back,
            new: new.mode,
        });
        drop(pending);
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            std::thread::sleep(me.revert_after);
            let mut p = lock(&me.display_pending);
            if let Some(d) = p.as_ref().filter(|d| d.serial == serial) {
                eprintln!("alpd: screen setting not confirmed; going back");
                let back = me.display_set(&d.output, d.back).is_ok();
                *p = None;
                // On a failed set the marker stays: the watcher tries the
                // way back again every few seconds.
                if back && me.require_index {
                    let _ = std::fs::remove_file(display::PENDING);
                }
            }
        });
        Ok(Response::json(
            200,
            &json!({"revert_in": self.revert_after.as_secs()}),
        ))
    }

    /// `POST display/mode/keep`: keep the new mode, also after a restart,
    /// on this same screen only (review N-T56-2).
    fn display_keep(&self, req: &Request) -> Result<Response, Fail> {
        body(req)?;
        // The change stays waiting, and goes back in time, until all of it is
        // kept (audit K002-04).
        let not_kept = |e: String| {
            eprintln!("alpd: screen mode not kept: {e}");
            Fail::new("internal", "The setting was not saved. Please try again.")
        };
        let mut pending = lock(&self.display_pending);
        let d = pending.clone().ok_or_else(|| {
            Fail::new("display.no_pending", "There is no screen setting waiting.")
        })?;
        let screen = display::screen().and_then(|s| s.edid).map(|e| e.identity);
        let _write = lock(&PREFS_WRITE);
        let now = lock(&self.prefs).clone();
        let mut next = now.clone();
        next.mode = screen.map(|s| (d.new, s));
        if self.require_index
            && let Err(e) = std::fs::remove_file(display::PENDING)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(not_kept(e.to_string()));
        }
        if next != now {
            next.save_to(&self.prefs_file)
                .map_err(|e| not_kept(e.to_string()))?;
            *lock(&self.prefs) = next;
        }
        *pending = None;
        Ok(Response::json(200, &json!({})))
    }

    /// `POST display/mode/revert`: go back at once instead of waiting for
    /// the timer (the screen's Revert button).
    fn display_revert(&self, req: &Request) -> Result<Response, Fail> {
        body(req)?;
        let mut pending = lock(&self.display_pending);
        let d = pending.clone().ok_or_else(|| {
            Fail::new("display.no_pending", "There is no screen setting waiting.")
        })?;
        // The way back stays armed (timer and marker) until the screen
        // took the old mode: a failed set must not leave it black.
        self.display_set(&d.output, d.back)?;
        *pending = None;
        if self.require_index {
            let _ = std::fs::remove_file(display::PENDING);
        }
        Ok(Response::json(200, &json!({})))
    }

    /// In the background: go back from an unconfirmed mode change after an
    /// alpd restart, and set the kept mode each time the kiosk (cage)
    /// starts, when the same screen is connected.
    pub fn watch_display(self: &Arc<Self>) {
        self.restore_brightness();
        self.restore_keyboard();
        alp_live::scroll::apply(lock(&self.prefs).natural_scrolling);
        self.watch_sound();
        if !display::modes_supported() {
            return;
        }
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let mut seen: Option<(u64, i64)> = None;
            let mut tried = None;
            let mut tries = 0;
            loop {
                std::thread::sleep(Duration::from_secs(5));
                let Some((_, _, stamp)) = display::socket() else {
                    continue;
                };
                // Held for the whole look: a change made meanwhile would be
                // taken for one that was left behind (audit K002-03).
                let pending = lock(&me.display_pending);
                if pending.is_some() {
                    continue;
                }
                if let Some((output, back)) = std::fs::read_to_string(display::PENDING)
                    .ok()
                    .and_then(|t| display::parse_pending(&t))
                {
                    eprintln!("alpd: an unconfirmed screen setting was left; going back");
                    if me.display_set(&output, back).is_ok() {
                        let _ = std::fs::remove_file(display::PENDING);
                    }
                }
                if tried != Some(stamp) {
                    (tried, tries) = (Some(stamp), 0);
                    // A console that just started has the screen's own resolution.
                    *lock(&me.mode_now) = None;
                }
                if seen == Some(stamp) || tries >= 12 {
                    continue;
                }
                tries += 1;
                let kept = lock(&me.prefs).mode.clone();
                let Some((mode, screen)) = kept else {
                    seen = Some(stamp);
                    continue;
                };
                // Not there yet, or it did not take it: again at the next
                // look, for a minute (audit K002-05).
                let Some(now) = display::screen().and_then(|s| s.edid) else {
                    continue;
                };
                if now.identity != screen {
                    seen = Some(stamp);
                    continue;
                }
                let Ok(o) = me.display_output() else { continue };
                if !o.modes.iter().any(|m| m.mode == mode && !m.current)
                    || me.display_set(&o.name, mode).is_ok()
                {
                    seen = Some(stamp);
                }
            }
        });
    }

    /// `pairing` (ADR 0017): the open window, phones waiting for approval,
    /// paired devices and the mode.
    fn pairing_json(&self) -> Value {
        let wait = self.may_pair().err().map(|f| fail_json(&f));
        let mut p = lock(&self.pairing);
        let open = index::is_open();
        json!({
            // Why `pair/open` would refuse now, for the pages that offer
            // pairing (`null`: the gallery is ready).
            "wait": wait,
            "window_seconds": p.window_left(),
            "pending": p.pending().iter().map(|r| json!({
                "id": r.id, "name": r.name, "model": r.model, "os": r.os, "code": r.code,
                // ADR 0033 §16: approving replaces this phone's old entry.
                "again": open && r.paired_before(),
            })).collect::<Vec<_>>(),
            "devices": if open { pairing::devices().iter().map(pairing::Device::json).collect() } else { vec![] },
            "strict": open && pairing::strict(),
        })
    }

    fn full_state(&self) -> Value {
        let (remote_access, remote_relay) = {
            let p = lock(&self.prefs);
            (p.remote_access, p.remote_relay.clone())
        };
        let ports = live::ports();
        let dev = wifi::device();
        let ssid = lock(&self.ssid).clone();
        let ports_json: Vec<Value> = ports
            .iter()
            .map(|p| {
                json!({
                    "name": p.name,
                    "kind": if p.wifi { "wifi" } else { "wired" },
                    "state": match (&p.address, p.carrier) {
                        (Some(_), _) => "connected",
                        (None, true) => "waiting",
                        (None, false) => "off",
                    },
                    "address": p.address,
                    "ssid": if p.wifi { ssid.clone() } else { None },
                })
            })
            .collect();
        let address = live::main_address(&ports);
        let wifi_job = lock(&self.wifi_job).as_ref().map(Job::json);
        let (immich_state, mut phone) = self.immich_info(phone_addresses(&ports).0.as_deref());
        let mut pairing_v = self.pairing_json();
        let front = self.front();
        link_phones(&mut pairing_v, &mut phone);
        json!({
            "api": 1,
            "hardware": lock(&self.hardware).clone(),
            "network": {
                "online": address.is_some(),
                "address": address,
                "ports": ports_json,
                "wifi_present": dev.is_some(),
                // WPA3 switched off for this computer's Wi-Fi after a join
                // only worked with WPA2 (wifi::connect).
                "wpa3_off": wifi::wpa3_off(),
                "addresses": addresses_json(&ports),
                "job": wifi_job,
                // Settings > Network (ADR 0045): the kept IPv4 mode, and
                // the seconds left for a change waiting for "Keep".
                "ipv4_mode": self.net.mode(),
                "settings_pending": self.net.pending_seconds(),
                "settings_change": self.net.pending_change(),
                // Known Wi-Fi chips whose driver files may not be shipped
                // and are installed on the computer (ADR 0042).
                "drivers": alp_hw::wifidrivers::found(
                    std::path::Path::new("/sys"),
                    std::path::Path::new(alp_hw::wifidrivers::FIRMWARE_DIR),
                )
                .iter()
                // Installed ones stay listed (Remove); one that cannot be
                // installed in this version is not offered.
                .filter(|f| f.installed || wifidriver::ready(f.chip.plan))
                .map(|f| json!({
                    "pci_id": f.chip.pci_id,
                    "name": f.chip.name,
                    "limits": f.chip.limits,
                    "installed": f.installed,
                }))
                .collect::<Vec<_>>(),
                "drivers_job": lock(&self.driver_job).as_ref().map(Job::json),
            },
            "gpu": self.card_json(),
            "system": {"battery": lock(&self.battery).clone(), "release": release(), "build": build()},
            "pairing": pairing_v,
            "power": match lock(&self.power_job).as_ref() {
                Some(j) => json!({"state": "stopping", "job": j.json()}),
                None => json!({"state": "on", "job": null}),
            },
            "lock": {"state": index::lock_state(), "retry_after_seconds": lock(&self.tries).wait(),
                     "tpm": index::tpm_state(),
                     "protection": if index::lock_state() == "setup" { Value::Null } else { index::protection().into() }},
            "console": {"state": "open", "idle_lock_seconds": self.idle_lock().as_secs()},
            "setup": setup_json(),
            // What this alpd can do, so the console (Live UI 0.2.4) shows
            // only the flows it has: two-step recovery code (T42).
            "features": features(),
            "prefs": self.prefs_here(&front).json(),
            "home_photos": if index::is_open() { live_wall::state() } else { Value::Null },
            "clock": clock_json(),
            // What alpd did (the screen warns about the important ones).
            "events": events::recent_json()["events"],
            "update": self.update_json(),
            "install": live_install::state_json(),
            "display": display::state_json(&front),
            "keyboard": self.keyboard_state(),
            "sound": self.sound_state(),
            "speed_test": alp_live::speedtest::state_json(),
            // Never the session's address (plan, build note 3).
            "terminal": live_terminal::state_json(),
            "admin_shell": live_admin_shell::state_json(),
            "user_shell": live_user_shell::state_json(),
            "file_manager": live_fileman::state_json(),
            "tunnel": live_tunnel::state_json(remote_access, false, index::is_open(), &remote_relay),
            "index": self.space_json(index::MNT, index::is_open()),
            "archive": self.archive_state(),
            // Installed system (ADR 0028): "waiting" until the first start
            // made the pool from the installer's choices, then "made".
            "pool": if pool::record().is_some() { "made" } else if pool::seed_choose() { "choose" } else if pool::seed_reopen(false) { "reopen" } else if pool::seed_waiting() { "waiting" } else { "none" },
            "immich": with_room(immich_state, *lock(&self.room)),
            "phone": phone,
            "chain": match self.chain.get() {
                Some(c) => json!({"state": "member", "chain_id": c.chain_id, "role": c.role, "since": c.since}),
                None => json!({"state": "none", "chain_id": null, "role": null, "since": null}),
            },
        })
    }

    fn space_json(&self, at: &str, open: bool) -> Value {
        match index::usage(at).filter(|_| open) {
            Some((size, free)) => json!({"size_bytes": size, "free_bytes": free,
                "space": index::space_level(size, free, self.low_percent)}),
            None => json!({"size_bytes": 0, "free_bytes": 0, "space": "ok"}),
        }
    }

    fn archive_state(&self) -> Value {
        let job = lock(&self.archive_job).clone();
        let none_json = |state: &str, error: Option<Value>| {
            // Nothing open: the next archive's name is read again.
            name::closed();
            json!({"state": state, "place": null, "size_bytes": 0, "free_bytes": 0, "space": "ok",
                   "name": null,
                   "disks": pool::disk_names(),
                   "job": job.as_ref().map(Job::json), "error": error, "recovery": "none",
                   "serious": index::is_open() && (self.serious)()})
        };
        // A second disk joins or leaves an archive that stays in use.
        // Work on another disk (a check, a format, a new name) neither: the
        // archive is open and in use all that time.
        let beside = |id: &str| disk_add::keeps_open(id) || (other_disk(id) && archive::is_open());
        if Job::running(&job) && !job.as_ref().is_some_and(|j| beside(j.id)) {
            // Preparing a disk holds the shared job slot; no archive yet.
            // Nor while "Delete everything" runs (it deletes the archive
            // first, then erases the stick and waits for its restart).
            let none = job
                .as_ref()
                .is_some_and(|j| j.id == "disk.prepare" || j.id == "reset");
            return none_json(if none { "none" } else { "creating" }, None);
        }
        if !index::is_open() {
            return none_json(if archive_set_up() { "locked" } else { "none" }, None);
        }
        // Installed system (ADR 0028): the pool's disks not connected now,
        // by the names the user saw in the installer (ALP-STO-001).
        let missing = pool::missing_disks();
        let degraded = pool::is_degraded();
        let rec = pool::record();
        let saving = !degraded && rec.as_ref().is_some_and(|r| missing.len() <= r.can_lose());
        let disk_error = disk_add::missing_fail(rec.as_ref(), &missing, degraded, repair::noted())
            .unwrap_or_else(|| {
                look_only_fail(&missing, pool::look_only()).or_else(|| {
                    disk_missing_fail(
                        &missing,
                        pool::has_broken_disk(),
                        degraded,
                        saving,
                        // With a disk missing it only says where the newest
                        // photos may be: not when they are on what is left.
                        repair::state().filter(|_| missing.is_empty() || !repair::left_is_newest()),
                    )
                })
            });
        let status = archive::status();
        let disk_error = if plug::gone() {
            let by_itself = rec.as_ref().is_some_and(pool::Record::opens_again);
            Some(disk_away_fail(&missing, by_itself))
        } else {
            disk_error
        };
        match status {
            archive::Status::Open {
                place,
                size_bytes,
                free_bytes,
            } => json!({
                "state": "open",
                // What the family calls it (name.rs); `null`: no name yet.
                "name": name::of_open(),
                "place": place_json(place.as_ref(), &disk_add::holds_all(pool::record().as_ref())),
                // Every disk the archive is on, by name (owner report
                // 0.2.93: a two-disk copy named neither disk).
                "disks": pool::disk_names(),
                // The same as the kernel calls them (graphs of what they
                // read and write).
                "devices": match place.as_ref() {
                    Some(p) => pool::disk_of_part(&p.name).into_iter().collect(),
                    None => pool::devices(),
                },
                "size_bytes": size_bytes, "free_bytes": free_bytes,
                "space": index::space_level(size_bytes, free_bytes, self.low_percent),
                "job": job.as_ref().map(Job::json),
                "error": disk_error.as_ref().map(fail_json),
                "missing_disks": missing,
                "recovery": if self.has_recovery() { "set" } else { "none" },
                "password_reopen": archive::password_reopen(),
                // Settings of an earlier system wait for its password.
                "earlier_settings": sysbackup::waiting(),
                "serious": (self.serious)(),
                // The damage check of the photo disks (`null` without a
                // pool): "running", "paused" (goes on when idle) or "none".
                "check": poolcheck::json(),
                // A second disk that is joining (`null`: none), and why none
                // can be added now (`null`: it can).
                "adding": diskadd::json(pool::record().as_ref()),
                "add_disk_refused": diskadd::refusal_now(),
                // The broken disk a new one can replace now (`null`: none).
                "replaces": diskadd::replaces_now(),
                "replaces_part": diskadd::replaces_part_now(),
                // One disk or two, and whether damage can be repaired from
                // a second copy (`null` without a pool: a folder on a disk).
                // Nothing to say either while a disk of it is lost: that is
                // `error`, and a second disk cannot be added to it.
                "safety": pool::record().filter(|r| r.lost == 0).map(|r| {
                    let (disks, repairs) = r.safety();
                    json!({"disks": disks, "repairs": repairs})
                }),
                // Locked files (owner 2026-11-29): only then is there a
                // recovery code. The pool says so in its record, Live's
                // archive in its format; the level only without either.
                "encrypted": archive_encrypted(
                    pool::record().map(|r| r.encrypted),
                    archive::record().map(|r| r.format),
                    index::plain,
                ),
            }),
            // Closed for an install that takes it along: it opens in the
            // installed system, or here again when that fails (ADR 0109).
            archive::Status::Missing(_) if live_install::holds_archive() => {
                let mut v = none_json("opening", None);
                v["name"] = json!(name::last_seen());
                v
            }
            // Owner report 0.2.93: after a restart and sign-in the
            // archive's unit is still opening it (a few seconds: each
            // encrypted disk's key, the mount); that is not a missing disk,
            // so no warning while it runs.
            // Review S1: only while it runs, at most 3 minutes; a try that
            // took longer (or that systemd ended at its time limit) is a
            // real error below, not "opening" for ever.
            archive::Status::Missing(why) => match archive_opening() {
                Opening::Running => {
                    let mut v = none_json("opening", None);
                    v["missing_disks"] = json!(missing);
                    v["name"] = json!(name::last_seen());
                    v
                }
                opening => {
                    // A disk that showed up after the start stopped waiting for
                    // it (field report 0.2.89: a USB photos disk on a real
                    // computer): open the pool again, no restart needed.
                    if missing.is_empty() && pool::open_again_due() {
                        systemctl(&["start", "--no-block", "alp-live-archive.service"]);
                    }
                    // It took too long, with every disk there: a very large
                    // archive needs more than the unit's time the first time
                    // it is read, and less the next. Not for ever.
                    if opening == Opening::TooLong && missing.is_empty() {
                        let mut late = lock(&self.late);
                        if late.again(Instant::now()) {
                            eprintln!("alpd: opening the archive took too long; trying once more");
                            systemctl(&["start", "--no-block", ARCHIVE_UNIT]);
                        }
                    }
                    let names = pool::disk_names();
                    let why = if opening == Opening::TooLong && missing.is_empty() {
                        OPEN_TOO_LONG.to_string()
                    } else {
                        why
                    };
                    let why = if !missing.is_empty() {
                        format!(
                            "The archive could not be opened because {} {} not connected. Connect {}: the archive then opens by itself.",
                            list_names(&missing),
                            if missing.len() == 1 { "is" } else { "are" },
                            if missing.len() == 1 { "it" } else { "them" },
                        )
                    } else if names.is_empty() {
                        why
                    } else {
                        // Name the disks it is on, so the user knows which one
                        // to look at.
                        format!(
                            "{why} {} {}.",
                            if names.len() == 1 {
                                "Its disk:"
                            } else {
                                "Its disks:"
                            },
                            list_names(&names),
                        )
                    };
                    let mut v = none_json(
                        "missing",
                        Some(fail_json(&Fail::new("archive.missing", why))),
                    );
                    v["missing_disks"] = json!(missing);
                    v["name"] = json!(name::last_seen());
                    v
                }
            },
            archive::Status::None => match job.as_ref().and_then(|j| j.error.clone()) {
                Some(e) => none_json("failed", Some(fail_json(&e))),
                None => none_json("none", None),
            },
        }
    }

    /// Refresh the Immich block (slow calls to Immich and systemd) without
    /// holding the cache while asking; at most every [`IMMICH_CACHE`].
    fn refresh_immich(&self) {
        // Work on a copy: the state answer reads the cache meanwhile.
        let mut c = {
            let g = lock(&self.immich);
            if g.at.is_some_and(|t| t.elapsed() <= IMMICH_CACHE) {
                return;
            }
            g.clone()
        };
        let st = immich::state();
        if st == immich::State::Starting {
            // An unpack that is moving is not a stuck start: the 10-minute
            // clock (and the restart kick) begin when it ended. Restarting
            // the gallery in the middle threw the unpack away (ADR 0015
            // addendum 2026-12-14).
            match immich::load_now().filter(immich::load_busy) {
                Some(l) => {
                    let idle =
                        load_idle_for(&mut c.load_moved, (l.part, l.bytes_done), Instant::now());
                    if idle.as_secs() < LOAD_STALL_SECS {
                        c.starting_since = Some(Instant::now());
                    }
                }
                None => c.load_moved = None,
            }
            let since = *c.starting_since.get_or_insert_with(Instant::now);
            // Nobody started it (e.g. alpd restarted): start it, at
            // most once a minute, never while paused for space or while the
            // archive is being copied (phones would write into the copy).
            if self.require_index
                && since.elapsed() > Duration::from_secs(20)
                && c.kicked
                    .is_none_or(|k| k.elapsed() > Duration::from_secs(60))
                && *lock(&self.room) != Room::Stopped
                && immich::unit_inactive()
                && self.start_photos_if_idle()
            {
                eprintln!("alpd: the photo service was not running; starting it");
                c.kicked = Some(Instant::now());
            }
        } else {
            c.starting_since = None;
        }
        // The gallery waits for the family account's key: when the photo
        // service is up, set up and has none, make it (no password needed:
        // the family account only ever gets a random password of its own).
        if self.require_index
            && st == immich::State::Ready
            && index::lock_state() == "open"
            && !immich::family_ready()
            && !immich_restore::pending()
        {
            self.start_family_worker();
        }
        let secs = c.starting_since.map(|t| t.elapsed().as_secs());
        let (word, error) = match &st {
            immich::State::Off => ("off", Value::Null),
            immich::State::Starting => ("starting", Value::Null),
            immich::State::Ready => ("ready", Value::Null),
            immich::State::Failed(m) => {
                ("failed", fail_json(&Fail::new("immich.failed", m.clone())))
            }
        };
        // The gallery of an archive opened with a new stick is being put
        // back (ADR 0025): say so instead of "still starting".
        let restoring = st == immich::State::Starting && immich_restore::pending();
        // Feature restore_ask: on an archive that is not encrypted the
        // person is asked first (`POST gallery/restore`).
        let restore_ask = restoring && immich_restore::asking();
        // No endless spinner (UX strategy 0.2.89): after this long the
        // gallery counts as not starting and the screen offers Restart.
        let stuck = !restoring
            && (matches!(st, immich::State::Failed(_))
                || secs.is_some_and(|s| s >= GALLERY_STUCK_SECS));
        c.state = json!({
            "state": word, "error": error,
            "restoring": restoring,
            "restore_ask": restore_ask,
            "stuck": stuck,
            "detail": if restore_ask {
                Some("This backup disk holds a gallery from before. Choose whether to bring it back.".to_string())
            } else if restoring {
                Some("Bringing your gallery back from the backup disk. This can take some minutes.".to_string())
            } else if stuck && st == immich::State::Starting {
                Some("The gallery didn't start after 10 minutes. Press Restart gallery. If it happens again, save the log for help.".to_string())
            } else if st == immich::State::Ready && immich::family_key().is_none() {
                Some(lock(&self.family.last_error).clone().map_or_else(
                    || "Almost ready: making the gallery's sign-in. This takes a moment.".to_string(),
                    |e| {
                        format!(
                            "Almost ready: waiting for the photo service to accept the gallery's sign-in. Trying again every 30 seconds. Last answer: {e}"
                        )
                    },
                ))
            } else if st == immich::State::Off && index::is_open() {
                Some("The photo service is waiting for the archive disk to open. If the disk is locked or not plugged in, unlock or connect it.".to_string())
            } else {
                secs.map(immich::detail)
            },
            "seconds_starting": secs,
            "console_url": (st == immich::State::Ready).then_some(immich::CONSOLE_URL),
            // Feature gallery_session: set once the gallery proxy can answer.
            "gallery_url": (st == immich::State::Ready && immich::family_key().is_some())
                .then_some(immich::GALLERY_URL),
        });
        let fam = if st == immich::State::Ready {
            immich::family()
        } else {
            None
        };
        work_list::photos(fam.as_ref().map(|f| f.photos));
        let devices: Vec<Value> = fam.as_ref().map_or(vec![], |f| {
            f.devices
                .iter()
                .map(|d| {
                    json!({
                        "id": d.id, "name": d.name, "os": d.os, "kind": d.kind,
                        "app_version": d.app_version, "last_seen": d.last_seen,
                        "pairing": d.pairing,
                    })
                })
                .collect()
        });
        c.phone = json!({
            "account": fam.as_ref().map(|_| immich::FAMILY_EMAIL),
            "paired": !devices.is_empty(),
            "phones": devices.len(),
            // Null, not 0, while the photo service cannot say (QA U04).
            "photos": fam.as_ref().map(|f| f.photos),
            "last_upload": index::is_open().then(live_files::last_upload).flatten(),
            "devices": devices,
            "connected_now": if st == immich::State::Ready { immich::clients_now() } else { vec![] },
        });
        c.at = Some(Instant::now());
        lock(&self.immich).answered(c);
    }

    /// Immich state and the phone block, as the background refresh left
    /// them ([`Live::watch_immich`]): the state never waits for Immich (an
    /// Immich that is starting can hold a request for its 30 s timeout; CI
    /// run 41011716279, T-LIVE-02 TPM case).
    fn immich_info(&self, address: Option<&str>) -> (Value, Value) {
        let c = lock(&self.immich);
        let mut phone = c.phone.clone();
        phone["server_url"] = if phone["account"].is_null() {
            Value::Null
        } else {
            address
                .map(|a| immich_app_url(&server_url(a), pairing::strict()))
                .into()
        };
        (c.state.clone(), phone)
    }

    fn networks(&self) -> Result<Response, Fail> {
        let dev = wifi::device().ok_or_else(no_wifi)?;
        let nets = wifi::scan(&dev);
        *lock(&self.networks) = nets.clone();
        Ok(Response::json(
            200,
            &json!({"networks": nets.iter().map(|n| json!({
                "ssid": n.ssid, "security": n.security, "signal": n.signal, "connected": n.connected,
                "known": wifi::saved(n)
            })).collect::<Vec<_>>()}),
        ))
    }

    fn wifi_connect(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let ssid = field(&b, "ssid")?
            .as_str()
            .ok_or_else(|| Fail::new("request.json", "\"ssid\" must be text."))?
            .to_string();
        let password = zeroize::Zeroizing::new(
            b.get("password")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        );
        // Join with the password stored from an earlier time.
        let saved = password.is_empty() && b.get("saved").and_then(Value::as_bool) == Some(true);
        let dev = wifi::device().ok_or_else(no_wifi)?;
        // Of two networks with one name: a password is for the one that asks
        // for it, never for an open one that calls itself the same.
        let pick = |l: &[wifi::Network]| {
            let named = l.iter().filter(|n| n.ssid == ssid);
            named
                // A stored password: only the network that asks for it.
                .filter(|n| !saved || n.security == "psk")
                .min_by_key(|n| (n.security == "open") != password.is_empty())
                .cloned()
        };
        let mut net = pick(&lock(&self.networks));
        if net.is_none() {
            let nets = wifi::scan(&dev);
            net = pick(&nets);
            *lock(&self.networks) = nets;
        }
        let net = net.ok_or_else(|| {
            Fail::new(
                "wifi.not_found",
                "This network is not in range any more. Please look again.",
            )
        })?;
        wifi::check_connect(&net.security, &password, saved && wifi::saved(&net))?;
        let job = {
            let mut j = lock(&self.wifi_job);
            if Job::running(&j) {
                return Err(Fail::new(
                    "wifi.busy",
                    "ALP-OS is already joining a network.",
                ));
            }
            let job = Job::start(
                "wifi.connect",
                "joining",
                &format!("Connecting to {}…", net.ssid),
                None,
            );
            *j = Some(job.clone());
            job
        };
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let set = |f: &dyn Fn(&mut Job)| {
                if let Some(j) = lock(&me.wifi_job).as_mut() {
                    f(j);
                }
            };
            let progress = |m: &str| set(&|j| j.message = m.to_string());
            let r = job::caught(|| wifi::connect(&dev, &net, &password, &progress));
            let note = match r.unwrap_or_else(|| {
                Err(Fail::new(
                    "wifi.failed",
                    "ALP-OS could not join this network. Please try again.",
                ))
            }) {
                Ok(n) => n,
                Err(e) => {
                    set(&|j| {
                        j.state = "failed";
                        j.message = e.message.clone();
                        j.error = Some(e.clone());
                    });
                    // Why it did not join stands only in this start's log,
                    // and setup has no page to save it from (ADR 0093).
                    match live::diag_save() {
                        Ok(name) => eprintln!("alp: Wi-Fi: diagnosis saved: {name}"),
                        Err(e) => eprintln!("alp: Wi-Fi: diagnosis not saved: {e}"),
                    }
                    return;
                }
            };
            // iwd may have made the interface again after a second try.
            let dev = wifi::device().unwrap_or(dev);
            set(&|j| {
                j.step = "address".into();
                j.message = "Connected. Waiting for an address from the router…".into();
            });
            for _ in 0..40 {
                if live::ports()
                    .iter()
                    .any(|p| p.name == dev && p.address.is_some())
                {
                    set(&|j| {
                        j.state = "done";
                        j.step = "done".into();
                        j.message = match &note {
                            Some(n) => format!("{n} ALP-OS is on your home network."),
                            None => "Connected. ALP-OS is on your home network.".into(),
                        };
                    });
                    return;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            let e = Fail::new(
                "wifi.no_address",
                "Connected, but the router did not give an address. Waiting again may help.",
            );
            set(&|j| {
                j.state = "failed";
                j.message = e.message.clone();
                j.error = Some(e.clone());
            });
        });
        Ok(Response::json(202, &json!({"job": job.json()})))
    }

    /// `POST archive/create-pool` (installed system, ADR 0028): make the
    /// encrypted pool on the disks the user confirmed in the installer.
    /// No body: the installer's seed says which disks; nothing else is
    /// ever touched. Runs as the `archive.create` job.
    ///
    /// `{without_lost: true}`: see `archive/reopen-pool` (an old archive
    /// without encryption).
    fn archive_create_pool(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let without_lost = body(req)?["without_lost"] == true;
        if self.require_index && !pool::seed_waiting() {
            return Err(Fail::new(
                "archive.no_pool_plan",
                "There is no disk plan from the installation to set up.",
            ));
        }
        // ADR 0032: the disks are chosen on the screen first
        // (`install/start` with `first_start`), then this makes the pool.
        if pool::seed_choose() {
            return Err(Fail::new(
                "archive.choose_disks",
                "Choose the disks for your photos first.",
            ));
        }
        if pool::seed_reopen(true) {
            return Err(Fail::new(
                "archive.reopen_needed",
                "These disks hold an archive: type its recovery words to open it (12 words, or 15 on papers from versions before 0.3).",
            ));
        }
        // Only a level that is surely encrypted counts as encrypted here:
        // when unsure, the stick refuses and the installed system's
        // `pool::create` stops with its own retryable error.
        let encrypted = matches!(index::files_encrypted(), Ok(true));
        if !encrypted {
            let mut on_stick = lock(&self.hardware)["on_stick"].as_bool();
            if on_stick.is_none() {
                on_stick = hardware_json()["on_stick"].as_bool();
            }
            if let Some(f) = create_pool_refusal(on_stick, false, pool::seed_plain_reopen()) {
                return Err(f);
            }
        }
        let mut job = Job::start(
            "archive.create",
            "preparing",
            "Preparing your disks…",
            Some(0),
        );
        // `pool::create` never asks whether to stop.
        job.whole = true;
        {
            let mut j = lock(&self.archive_job);
            if Job::running(&j) {
                return Err(Fail::new(
                    "archive.busy",
                    "The archive is being created already.",
                ));
            }
            *j = Some(job.clone());
        }
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let res = me.drive("archive.create", |say| {
                pool::create(without_lost, &mut |m| {
                    say(&job::Update::step("creating", m, 50))
                })
                .map_err(|e| job::End::Failed {
                    code: e.code,
                    step: "creating",
                    message: e.detail,
                })
            });
            if res.is_ok() {
                systemctl(&["start", "alp-live-archive.service"]);
                systemctl(&["start", "--no-block", immich::UNIT]);
            }
            me.finish(&res);
        });
        Ok(Response::json(202, &json!({"job": job.json()})))
    }

    /// `POST archive/reopen-pool {words, passphrase?}` (installed system,
    /// plan 0.2.8-reopen-archive): open the old archive disks the installer
    /// seed names with the recovery words and give them the new pool
    /// key. Every disk is checked with the words before anything changes,
    /// so a wrong code changes nothing. Runs as the `archive.reopen` job.
    ///
    /// `{password}` instead of `words` (ADR 0041, owner 2026-12-22): the
    /// ALP-OS Password from before opens the disks' password slots; it
    /// must be the password this system was just set up with (checked as
    /// sign-in, with its back-off), so nothing new is asked.
    ///
    /// `{without_lost: true}` beside either: a disk of that archive is lost
    /// for good; it opens only to look and to copy out (ADR 0041).
    fn archive_reopen_pool(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let without_lost = b["without_lost"] == true;
        if b.get("words").is_none()
            && let Some(p) = b.get("password")
        {
            let pw = zeroize::Zeroizing::new(
                p.as_str()
                    .ok_or_else(|| Fail::new("request.json", "\"password\" must be text."))?
                    .to_string(),
            );
            if !pool::seed_reopen(true) {
                return Err(Fail::new(
                    "archive.no_pool_plan",
                    "There is no old archive from the installation to open.",
                ));
            }
            self.check_password_keep_tries(&pw)?;
            return self.reopen_pool_job(
                "Checking your password…",
                Box::new(move |say| pool::reopen_with_password(&pw, without_lost, say)),
                archive::PASSWORD_WRONG,
            );
        }
        let typed = zeroize::Zeroizing::new(
            field(&b, "words")?
                .as_str()
                .ok_or_else(|| Fail::new("request.json", "\"words\" must be text."))?
                .to_string(),
        );
        let passphrase = zeroize::Zeroizing::new(
            b.get("passphrase")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        );
        // The ALP-OS Password this system was just set up with, sent with
        // the words (restore screen, "No, set a new one" or a password
        // that did not open it): once the words opened the archive, the
        // disks' password slots move to it (ADR 0041), so the old password
        // stops opening it. Checked as sign-in first.
        let new_pw = match b.get("password") {
            None | Some(Value::Null) => None,
            Some(Value::String(p)) => Some(zeroize::Zeroizing::new(p.clone())),
            Some(_) => return Err(Fail::new("request.json", "\"password\" must be text.")),
        };
        if !pool::seed_reopen(true) {
            return Err(Fail::new(
                "archive.no_pool_plan",
                "There is no old archive from the installation to open.",
            ));
        }
        self.password_wait()?;
        let RecoveryInput::Secret(secret) = recovery_input(&typed, &passphrase)? else {
            return Err(Fail::new(
                "recovery.old_archive",
                "This is an old 64-letter key; this archive opens with its recovery words.",
            ));
        };
        if let Some(pw) = &new_pw {
            self.check_password_keep_tries(pw)?;
        }
        self.reopen_pool_job(
            "Checking your recovery words…",
            Box::new(move |say| {
                pool::reopen(&secret, without_lost, say)?;
                if let Some(pw) = new_pw {
                    sync_after_reopen(&pw);
                }
                Ok(())
            }),
            archive::RECOVERY_WRONG,
        )
    }

    /// `POST archive/reopen-pool/cancel`: "Back" after an old archive did not
    /// open. On the stick only: an installed system has no other way to
    /// choose its disks again.
    fn archive_reopen_cancel(&self) -> Result<Response, Fail> {
        let mut job = lock(&self.archive_job);
        if Job::running(&job) {
            return Err(Fail::new("archive.busy", "The archive is being opened."));
        }
        if self.on_stick() != Some(true) {
            return Err(Fail::new(
                "archive.no_pool_plan",
                "There is no old archive from the installation to open.",
            ));
        }
        pool::forget_reopen().map_err(|e| {
            eprintln!("alpd: the choice of the old archive: {e}");
            Fail::new(
                "archive.not_closed",
                "The old archive could not be closed. Please try again.",
            )
        })?;
        *job = None;
        Ok(Response::json(200, &json!({})))
    }

    /// `POST archive/test-old {disk, words, passphrase?}` or `{disk,
    /// password}` (restore screen, demo 0.28 order, owner 2026-12-22):
    /// before this system has a password (setup state: on the stick, or an
    /// installed system's first start), does this open the encrypted old
    /// archive on `disk`? Read only (`pool::test_old`, only disks that are
    /// an old ALP-Archive); one check at a time; a wrong answer counts
    /// like a wrong password, a right one resets the count.
    /// `{disk}` alone: an old archive without encryption.
    /// `{"opens": bool, "disks": [names], "missing": n}`: `disks` are all
    /// the connected disks of that archive ([`pool::whole_old`]), `missing`
    /// how many of its disks are not connected.
    fn archive_test_old(&self, req: &Request) -> Result<Response, Fail> {
        // One check at a time: guesses sent at once would all pass the
        // wait before the first failure counts (review of 75d3f3c, item 2).
        static TESTING: Mutex<()> = Mutex::new(());
        let _one = TESTING.try_lock().map_err(|_| {
            Fail::new(
                "archive.busy",
                "ALP-OS is still checking the last answer. Please wait a moment.",
            )
        })?;
        let b = body(req)?;
        let disk = field(&b, "disk")?
            .as_str()
            .ok_or_else(|| Fail::new("request.json", "\"disk\" must be text."))?
            .to_string();
        let res = if let Some(w) = b.get("words") {
            let typed = zeroize::Zeroizing::new(
                w.as_str()
                    .ok_or_else(|| Fail::new("request.json", "\"words\" must be text."))?
                    .to_string(),
            );
            let passphrase = zeroize::Zeroizing::new(
                b.get("passphrase")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            );
            self.password_wait()?;
            let RecoveryInput::Secret(secret) = recovery_input(&typed, &passphrase)? else {
                return Err(Fail::new(
                    "recovery.old_archive",
                    "This is an old 64-letter key; this archive opens with its recovery words.",
                ));
            };
            old_disks(&disk, pool::OldSecret::Words(&secret))
        } else if b.get("password").is_none() {
            // No secret, so nothing to guess: no wait and no count.
            return match pool::whole_old(&disk, None) {
                Ok(Some(w)) => Ok(whole_json(&w)),
                Ok(None) => Ok(Response::json(200, &json!({"opens": false}))),
                Err(e) => Err(old_failed(e)),
            };
        } else {
            let pw = zeroize::Zeroizing::new(
                field(&b, "password")?
                    .as_str()
                    .ok_or_else(|| Fail::new("request.json", "\"password\" must be text."))?
                    .to_string(),
            );
            self.password_wait()?;
            old_disks(&disk, pool::OldSecret::Password(&pw))
        };
        match res {
            Ok(Some(w)) => {
                *lock(&self.tries) = Tries::default();
                Ok(whole_json(&w))
            }
            Ok(None) => {
                lock(&self.tries).failed();
                Ok(Response::json(200, &json!({"opens": false})))
            }
            Err(e) => Err(old_failed(e)),
        }
    }

    /// The `archive.reopen` job: `open` with its progress; `wrong` is the
    /// answer that means the words or password did not open the disks
    /// (counted like a wrong password).
    fn reopen_pool_job(
        self: &Arc<Self>,
        first: &str,
        open: ReopenFn,
        wrong: &'static str,
    ) -> Result<Response, Fail> {
        let job = Job::start("archive.reopen", "checking", first, Some(0));
        {
            let mut j = lock(&self.archive_job);
            if Job::running(&j) {
                return Err(Fail::new("archive.busy", "The archive is busy."));
            }
            *j = Some(job.clone());
        }
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let res = me.drive("archive.reopen", |say| {
                open(&mut |m| say(&job::Update::step("opening", m, 50))).map_err(|e| {
                    job::End::Failed {
                        code: pool::CODE_REOPEN,
                        step: if e == wrong { "words" } else { "opening" },
                        message: e,
                    }
                })
            });
            match &res {
                Ok(()) => {
                    *lock(&me.tries) = Tries::default();
                    systemctl(&["start", "alp-live-archive.service"]);
                    systemctl(&["start", "--no-block", immich::UNIT]);
                }
                Err(job::End::Failed { step: "words", .. }) => {
                    // Wrong words count like wrong passwords.
                    lock(&me.tries).failed();
                }
                Err(_) => {}
            }
            me.finish(&res);
        });
        Ok(Response::json(202, &json!({"job": job.json()})))
    }

    fn archive_create(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let partuuid = field(&b, "partuuid")?
            .as_str()
            .ok_or_else(|| Fail::new("request.json", "\"partuuid\" must be text."))?
            .to_string();
        // `size_bytes` may still be sent by old clients; it is ignored: the
        // archive grows into the disk (ADR 0014).
        let serious = b.get("serious").and_then(Value::as_bool).unwrap_or(false);
        let pw = if serious {
            Some(zeroize::Zeroizing::new(
                field(&b, "password")?
                    .as_str()
                    .ok_or_else(|| Fail::new("request.json", "\"password\" must be text."))?
                    .to_string(),
            ))
        } else {
            None
        };
        // Level 3 (ADR 0016): the ALP password typed at setup, so the new
        // archive can be reopened with it from another stick right away.
        let alp_pw = match b.get("alp_password").and_then(Value::as_str) {
            Some(p) if !p.is_empty() && !serious => {
                self.check_password(p)?;
                Some(zeroize::Zeroizing::new(p.to_string()))
            }
            _ => None,
        };
        if archive_set_up() {
            return Err(Fail::new(
                "archive.exists",
                "An archive is already set up with this stick.",
            ));
        }
        if Job::running(&lock(&self.archive_job)) {
            return Err(Fail::new(
                "archive.busy",
                "The archive is being created already.",
            ));
        }
        if let Some(pw) = &pw {
            self.check_password(pw)?;
        }
        let p = archive::partitions()
            .into_iter()
            .find(|p| p.partuuid == partuuid)
            .ok_or_else(|| {
                Fail::new(
                    "archive.not_found",
                    "This place is not on this computer any more.",
                )
            })?;
        // Any disk but the one ALP-OS runs from (ADR 0046, proposed; was:
        // USB disks only). An operating system on it refuses it below.
        if !disks::may_write(&p.disk) {
            return Err(disk_locked());
        }
        if let Some(why) = archive::refusal(&p, None) {
            return Err(Fail::new("archive.refused", why.reason).with_code(why.code));
        }
        let pr = archive::probe(&p).map_err(|e| {
            Fail::new(
                "archive.refused",
                format!(
                    "ALP-OS could not read this disk ({e}). Unplug it, plug it in again and retry."
                ),
            )
            .with_code(archive::CODE_UNREADABLE)
        })?;
        if let Some(why) = archive::refusal(&p, Some(&pr)) {
            return Err(Fail::new("archive.refused", why.reason).with_code(why.code));
        }
        // Encryption only on an erased whole disk (owner decision
        // 2026-12-12): an encrypted archive is never made as a folder
        // beside files that are already on a disk.
        if !index::plain() && !archive::looks_erased(&p, &archive::partitions()) {
            return Err(Fail::new(
                "archive.needs_whole",
                "To encrypt, the disk must be erased and prepared for ALP-OS first. Choose \"Erase and prepare this disk\", or set up without encryption.",
            ));
        }
        if pw.is_some() && index::plain() {
            return Err(Fail::new(
                "archive.serious_plain",
                "This ALP-OS was set up without encryption, so strong protection cannot be turned on. Start over to encrypt it.",
            ));
        }
        if let Some(pw) = &pw {
            // Serious encryption: auto-unlock off before anything is made.
            index::set_serious(pw)?;
        }
        let job = Job::start(
            "archive.create",
            "preparing",
            "Preparing the disk…",
            Some(0),
        );
        {
            let mut j = lock(&self.archive_job);
            if Job::running(&j) {
                return Err(Fail::new(
                    "archive.busy",
                    "The archive is being created already.",
                ));
            }
            *j = Some(job.clone());
        }
        let me = Arc::clone(self);
        let cancel = Arc::clone(&job.cancel);
        std::thread::spawn(move || {
            let res = me.drive("archive.create", |say| {
                archive::create(&partuuid, &cancel, say)
            });
            if res.is_ok() {
                if let Some(p) = &alp_pw
                    && let Err(e) = archive::bind_password(p)
                {
                    eprintln!("alpd: password reopening not set: {e}");
                }
                // The open-at-start unit and Immich follow the new archive.
                systemctl(&["start", "alp-live-archive.service"]);
                systemctl(&["start", "--no-block", immich::UNIT]);
            }
            me.finish(&res);
        });
        Ok(Response::json(202, &json!({"job": job.json()})))
    }

    /// `POST disks/prepare` (ADR 0014): erase a whole disk and format it as
    /// exFAT, only with the admin password, the disk as plugged in now
    /// (`disk_id`) and exactly the partitions the user saw. Refuse a disk id
    /// that names the stick, whatever the screen sent; a computer's own disk
    /// only when it is blank (ADR 0046, proposed; `archive::prepare_check`
    /// asks the disk itself). The class is looked up again here. An
    /// unknown id is left to the caller's own "not plugged in" answer.
    /// (Unit tests run without real disks: `require_index` off.)
    /// What a format confirmation is bound to: the disk as it is now
    /// (unit tests have no real disks: the id alone).
    fn format_binding(&self, disk_id: &str) -> String {
        match archive::disk_of_id(disk_id) {
            Some(name) if self.require_index => format::binding(disk_id, name),
            _ => disk_id.to_string(),
        }
    }

    /// Not the disk ALP-OS runs from (formatting, owner 2026-12-12: a
    /// computer's own disks too, after the same warnings).
    fn not_system_disk(&self, disk_id: &str) -> Result<(), Fail> {
        match archive::disk_of_id(disk_id) {
            Some(name) if self.require_index && disks::is_system(name) => Err(disk_locked()),
            None if self.require_index => Err(disk_locked()),
            _ => Ok(()),
        }
    }

    fn external_disk(&self, disk_id: &str) -> Result<(), Fail> {
        match archive::disk_of_id(disk_id) {
            Some(name) if self.require_index && !disks::is_external(name) => Err(disk_locked()),
            // An id that does not resolve is refused (review M2): a race or
            // an odd name must never mean "go ahead".
            None if self.require_index => Err(disk_locked()),
            _ => Ok(()),
        }
    }

    /// `POST disks/eject` (T58): sync and switch off an external disk that
    /// is not open, so it can be pulled out.
    fn disks_eject(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let disk_id = text_field(&b, "disk_id")?;
        self.external_disk(&disk_id)?;
        if Job::running(&lock(&self.archive_job)) {
            return Err(busy());
        }
        if !self.require_index {
            return Ok(Response::json(200, &json!({})));
        }
        let (model, size_bytes) = disk_facts(&disk_id);
        disks::eject(&disk_id).map_err(|why| match why {
            "not_found" => format_refusal(archive::PrepareRefusal::NotFound),
            "locked" => disk_locked(),
            "backup" => Fail::new("disk.open", "This disk holds your archive and is in use. Shut down the system before unplugging it."),
            "open" => Fail::new("disk.open", "This disk is open. Close it in Files first, then eject it."),
            _ => Fail::new("disk.eject_failed", "The disk could not be switched off. Wait a moment and try again, or shut down the system before unplugging it."),
        })?;
        events::record(events::Event {
            at: events::now(),
            kind: "disk.eject",
            disk: model,
            size_bytes,
            mode: None,
            fs: None,
            result: "done",
            code: None,
        });
        Ok(Response::json(200, &json!({})))
    }

    /// `POST disks/rename` (demo 0.28): the name of one partition of an
    /// external disk that is not open. Asks for the ALP-OS Password, and
    /// holds the job slot while it writes. The name is never logged.
    fn disks_rename(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let (disk_id, shown) = disk_and_parts(&b)?;
        let part = text_field(&b, "partuuid")?;
        let name = text_field(&b, "name")?;
        self.external_disk(&disk_id)?;
        let pw = zeroize::Zeroizing::new(
            field(&b, "password")?
                .as_str()
                .ok_or_else(|| Fail::new("request.json", "\"password\" must be text."))?
                .to_string(),
        );
        self.check_password(&pw)?;
        let bad_name = || {
            Fail::new(
                "disk.rename_name",
                "This name cannot be used on this disk. Use a shorter one, with letters A to Z, digits, spaces, - or _.",
            )
        };
        // The longest any of them takes; the disk's own rule comes later.
        disks::new_name(&name, "ntfs").ok_or_else(bad_name)?;
        {
            let mut j = lock(&self.archive_job);
            if Job::running(&j) {
                return Err(busy());
            }
            *j = Some(Job::start(
                "disk.rename",
                "writing",
                "Writing the new name…",
                None,
            ));
        }
        let (model, size_bytes) = disk_facts(&disk_id);
        let res = if self.require_index {
            // Whatever happens, the slot is free again.
            job::caught(|| disks::rename(&disk_id, &shown, &part, &name))
                .unwrap_or(Err(disks::RenameRefusal::Failed))
        } else {
            Ok(())
        };
        // Only the slot was needed; the answer says how it went.
        *lock(&self.archive_job) = None;
        events::record(events::Event {
            at: events::now(),
            kind: "disk.rename",
            disk: model,
            size_bytes,
            mode: None,
            fs: None,
            result: if res.is_ok() { "done" } else { "failed" },
            code: None,
        });
        res.map_err(|why| match why {
            disks::RenameRefusal::Disk(r) => format_refusal(r),
            disks::RenameRefusal::Locked => disk_locked(),
            disks::RenameRefusal::Kind => Fail::new(
                "disk.rename_kind",
                "This kind of disk cannot be renamed here.",
            ),
            disks::RenameRefusal::Name => bad_name(),
            disks::RenameRefusal::Failed => Fail::new(
                "disk.rename_failed",
                "The disk could not be renamed. Your files on it were not touched. Unplug it, plug it in again and try once more.",
            ),
        })?;
        Ok(Response::json(200, &json!({})))
    }

    /// `POST disks/check` (T58): the job `disk.check`, a read-only check of
    /// a disk: its own health for every disk, its file systems only on one
    /// that is not in use, in a sandbox (review R8).
    fn disks_check(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let disk_id = text_field(&b, "disk_id")?;
        // `check_disk` decides itself what is read; nothing is written.
        if self.require_index && archive::disk_of_id(&disk_id).is_none() {
            return Err(format_refusal(archive::PrepareRefusal::NotFound));
        }
        let job = Job::start("disk.check", "checking", "Checking the disk…", Some(0));
        {
            let mut j = lock(&self.archive_job);
            if Job::running(&j) {
                return Err(busy());
            }
            *j = Some(job.clone());
        }
        let (model, size_bytes) = disk_facts(&disk_id);
        let event = move |result, code: Option<String>| {
            events::record(events::Event {
                at: events::now(),
                kind: "disk.check",
                disk: model.clone(),
                size_bytes,
                mode: None,
                fs: None,
                result,
                code,
            });
        };
        event("started", None);
        let me = Arc::clone(self);
        let cancel = Arc::clone(&job.cancel);
        std::thread::spawn(move || {
            let mut words = String::new();
            let res = me.drive("disk.check", |say| {
                words = (me.check)(&disk_id, &cancel, say)?;
                Ok(())
            });
            if res.is_ok()
                && let Some(j) = lock(&me.archive_job).as_mut()
            {
                j.message = words;
            }
            match &res {
                Ok(()) => event("done", None),
                Err(job::End::Cancelled) => event("stopped", None),
                Err(job::End::Failed { code, .. }) => event("failed", Some(code.to_string())),
            }
            me.finish(&res);
        });
        Ok(Response::json(202, &json!({"job": job.json()})))
    }

    fn disks_prepare(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let disk_id = field(&b, "disk_id")?
            .as_str()
            .ok_or_else(|| Fail::new("request.json", "\"disk_id\" must be text."))?
            .to_string();
        let shown: Vec<String> = field(&b, "partuuids")?
            .as_array()
            .and_then(|a| a.iter().map(|v| v.as_str().map(str::to_string)).collect())
            .ok_or_else(|| Fail::new("request.json", "\"partuuids\" must be a list of text."))?;
        // A computer's own disk too, only when it is empty (ADR 0046,
        // proposed; `archive::preparable` decides).
        self.not_system_disk(&disk_id)?;
        let pw = zeroize::Zeroizing::new(
            field(&b, "password")?
                .as_str()
                .ok_or_else(|| Fail::new("request.json", "\"password\" must be text."))?
                .to_string(),
        );
        self.check_password(&pw)?;
        if archive_set_up() {
            return Err(Fail::new(
                "archive.exists",
                "An archive is already set up with this stick.",
            ));
        }
        if Job::running(&lock(&self.archive_job)) {
            return Err(Fail::new(
                "archive.busy",
                "Something is being done with a disk; wait until it is finished.",
            ));
        }
        archive::prepare_check(&disk_id, &shown).map_err(|r| match r {
            archive::PrepareRefusal::NotFound => Fail::new(
                "disk.not_found",
                "This disk is not plugged in any more. Look at the list of disks again.",
            ),
            archive::PrepareRefusal::Changed => Fail::new(
                "disk.changed",
                "What is on this disk changed. Look at the list of disks again.",
            ),
            archive::PrepareRefusal::Refused(m) => {
                Fail::new("disk.refused", m).with_code(archive::CODE_NO_PREPARE)
            }
        })?;
        let job = Job::start("disk.prepare", "checking", "Checking the disk…", Some(0));
        {
            let mut j = lock(&self.archive_job);
            if Job::running(&j) {
                return Err(Fail::new(
                    "archive.busy",
                    "Something is being done with a disk; wait until it is finished.",
                ));
            }
            *j = Some(job.clone());
        }
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let res = me.drive("disk.prepare", |say| {
                archive::prepare_disk(&disk_id, &shown, say)
            });
            me.finish(&res);
        });
        Ok(Response::json(202, &json!({"job": job.json()})))
    }

    /// `POST disks/format/estimate` (T49): what is on the disk as plugged in
    /// now, and what a format does. Nothing is written.
    fn disks_format_estimate(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let (disk_id, shown) = disk_and_parts(&b)?;
        self.not_system_disk(&disk_id)?;
        if Job::running(&lock(&self.archive_job)) {
            return Err(busy());
        }
        let e = format::estimate(&disk_id, &shown).map_err(format_refusal)?;
        let confirm = lock(&self.confirms)
            .issue(&disk_id, self.format_binding(&disk_id))
            .ok_or_else(|| {
                Fail::new("internal", "The disk could not be prepared for formatting.")
            })?;
        Ok(Response::json(
            200,
            &json!({
                "size_bytes": e.size_bytes,
                "bytes_used": e.bytes_used,
                "files": Value::Null,
                "confirm": confirm,
                "warnings": e.warnings,
                "archive_share": e.archive_share,
                "quick": {"text": format::QUICK_TEXT, "seconds": 60},
            }),
        ))
    }

    /// `POST disks/format` (T49, Advanced > Disks): format an external disk
    /// that is not the archive's, the quick way, with the admin password
    /// and exactly the partitions the user saw. The screen shows the
    /// warning and the slide (disk name on the last screen); the server
    /// checks the disk again here and in the job.
    fn disks_format(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let (disk_id, shown) = disk_and_parts(&b)?;
        self.not_system_disk(&disk_id)?;
        if !field(&b, "mode")?.as_str().is_some_and(format::mode_ok) {
            return Err(Fail::new("request.json", "\"mode\" must be \"quick\"."));
        }
        let label = b
            .get("label")
            .map(|v| v.as_str().ok_or(()))
            .transpose()
            .ok()
            .flatten()
            .unwrap_or("");
        let fs_kind = match b.get("fs") {
            None => format::Fs::Exfat,
            Some(v) => v.as_str().and_then(format::fs_named).ok_or_else(|| {
                Fail::new("request.json", "\"fs\" must be \"exfat\" or \"ext4\".")
            })?,
        };
        let label = format::label_for(label, fs_kind).ok_or_else(|| {
            Fail::new(
                "request.json",
                if fs_kind == format::Fs::Ext4 {
                    "The name may have up to 16 letters, digits, spaces, - or _."
                } else {
                    "The name may have up to 11 letters, digits, spaces, - or _."
                },
            )
        })?;
        let confirm = b
            .get("confirm")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let pw = zeroize::Zeroizing::new(
            field(&b, "password")?
                .as_str()
                .ok_or_else(|| Fail::new("request.json", "\"password\" must be text."))?
                .to_string(),
        );
        self.check_password(&pw)?;
        if Job::running(&lock(&self.archive_job)) {
            return Err(busy());
        }
        // The estimate the person saw, for exactly this disk state (R4).
        if !lock(&self.confirms).take(&disk_id, &self.format_binding(&disk_id), &confirm) {
            return Err(Fail::new(
                "format.confirm_stale",
                "The disk changed or too much time passed. Look at it again before formatting.",
            ));
        }
        if self.require_index {
            format::check(&disk_id, &shown).map_err(format_refusal)?;
            // Flow diagram 5: a disk with an operating system is erased only
            // when the red confirm and the password come in this request.
            let w = format::disk_warnings(&disk_id, &shown).map_err(format_refusal)?;
            os_erase_allowed(&w, &b)?;
        }
        let job = Job::start("disk.format", "checking", "Checking the disk…", Some(0));
        {
            let mut j = lock(&self.archive_job);
            if Job::running(&j) {
                return Err(busy());
            }
            *j = Some(job.clone());
        }
        // The audit line (T58, R5): what alpd does to which disk.
        let (model, size_bytes) = disk_facts(&disk_id);
        let event = move |result, code: Option<String>| {
            events::record(events::Event {
                at: events::now(),
                kind: "disk.format",
                disk: model.clone(),
                size_bytes,
                mode: Some("quick"),
                fs: Some(fs_kind.name()),
                result,
                code,
            });
        };
        event("started", None);
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let req = FormatReq {
                disk_id,
                shown,
                fs: fs_kind,
                label,
            };
            let mut how = String::new();
            let res = me.drive("disk.format", |say| {
                how = (me.format)(&req, say)?;
                Ok(())
            });
            if res.is_ok()
                && let Some(j) = lock(&me.archive_job).as_mut()
            {
                // Review W3: the method actually used.
                j.message = format!("Done: the disk is formatted ({how}).");
            }
            match &res {
                Ok(()) => event("done", None),
                Err(job::End::Cancelled) => event("stopped", None),
                Err(job::End::Failed { code, .. }) => event("failed", Some(code.to_string())),
            }
            me.finish(&res);
        });
        Ok(Response::json(202, &json!({"job": job.json()})))
    }

    /// Run an archive job's work on this thread: every update goes to the
    /// job at once (the API only copies it, so `GET state` never waits for
    /// the work), and to the journal with the `ALP-JOB` prefix at every
    /// step change and at least every 15 s.
    fn drive(
        &self,
        id: &'static str,
        work: impl FnOnce(job::Progress) -> Result<(), job::End>,
    ) -> Result<(), job::End> {
        let started = Instant::now();
        let mut gate = job::LogGate::default();
        // A bug in the work ends the job in words: the slot is free again,
        // and what the caller does after a failure still runs.
        let res = job::caught(|| {
            work(&mut |u| {
                let text = {
                    let mut g = lock(&self.archive_job);
                    let Some(j) = g.as_mut() else { return };
                    j.apply(u);
                    gate.pass(started.elapsed(), u.step, Duration::from_secs(15))
                        .then(|| j.text())
                };
                if let Some(t) = text {
                    eprintln!("{}", job::log_line(id, u));
                    if self.require_index {
                        job::save_last(&t);
                    }
                }
            })
        })
        .unwrap_or_else(|| {
            // Start over shows its message as it is.
            let says = if id == "reset" {
                "Start over stopped because of an error in ALP-OS. Please try again."
            } else {
                FELL
            };
            Err(job::End::failed(fell_code(id), "", says))
        });
        eprintln!("{}", job::end_line(id, &res, started.elapsed().as_secs()));
        res
    }

    /// The end of an archive-creation job: `done`, `cancelled`, or `failed`
    /// with the catalog code and a plain message.
    fn finish(&self, res: &Result<(), job::End>) {
        let text = {
            let mut g = lock(&self.archive_job);
            let Some(j) = g.as_mut() else { return };
            match res {
                Ok(()) => j.state = "done",
                Err(job::End::Cancelled) => {
                    j.state = "cancelled";
                    j.message =
                        "Stopped. The disk test file and the unfinished archive folder were removed."
                            .into();
                }
                Err(job::End::Failed { code, message, .. }) => {
                    let f = if j.id == "reset" {
                        // Already a whole sentence that says what to do
                        // (`reset_outcome`): "try again" only where it can work.
                        Fail::new("reset.failed", message.clone())
                    } else if j.id == "archive.reopen" && message == archive::RECOVERY_WRONG {
                        Fail::new(
                            "recovery.wrong",
                            "These words do not open this archive. Nothing was changed; please check them and try again.",
                        )
                    } else if j.id == "archive.reopen" && message == archive::PASSWORD_WRONG {
                        // The restore screen offers the 12 words instead.
                        Fail::new(
                            "restore.password_wrong",
                            "This password does not open this archive. Nothing was changed. Use your 12 recovery words.",
                        )
                    } else if j.id == "archive.reopen" && message == pool::NO_PASSWORD_SLOT {
                        Fail::new("restore.no_password_slot", pool::NO_PASSWORD_SLOT)
                    } else if message == pool::ONE_MISSING {
                        // The screen offers to open it without that disk.
                        Fail::new(
                            "restore.one_missing",
                            "This archive is on more than one disk, and one of them is not connected. Nothing was changed.",
                        )
                    } else if message == pool::NOT_ALL_LEFT {
                        Fail::new(
                            "restore.not_all_left",
                            "The missing disk held files that are on no other disk, so this archive cannot be opened without it. Nothing was changed.",
                        )
                    } else if j.id == "archive.reopen" {
                        Fail::new(
                            "archive.failed",
                            format!(
                                "ALP-OS could not open the old archive ({message}). Nothing was erased on it."
                            ),
                        )
                    } else if j.id == "disk.prepare" {
                        Fail::new(
                            "disk.failed",
                            format!("ALP-OS could not prepare this disk ({message})."),
                        )
                    } else if disk_add::keeps_open(j.id) {
                        disk_add::failed(j.id, message)
                    } else if j.id == "disk.format" {
                        Fail::new(
                            "disk.format_failed",
                            format!("The disk was not formatted completely: {message}."),
                        )
                    } else {
                        Fail::new(
                            "archive.failed",
                            format!(
                                "ALP-OS could not create the locked archive ({message}). Nothing was deleted; an ALPArchive folder may be left on that disk."
                            ),
                        )
                    }
                    .with_code(code);
                    j.state = "failed";
                    j.message = f.message.clone();
                    j.error = Some(f);
                }
            }
            j.moved = Instant::now();
            j.text()
        };
        if self.require_index {
            job::save_last(&text);
            if matches!(res, Err(job::End::Failed { .. })) {
                // Field logs for the owner, without asking (ALP-REPORT).
                std::thread::spawn(|| match live::diag_save() {
                    Ok(name) => {
                        eprintln!("{} diagnosis saved on the stick: {name}", job::LOG_PREFIX)
                    }
                    Err(e) => eprintln!("{} diagnosis not saved: {e}", job::LOG_PREFIX),
                });
            }
        }
    }

    /// `POST reset/confirm`: the second ("last chance") step of Delete
    /// everything. Needs the password again; answers a single-use token
    /// that `POST reset` takes within the confirm limit. Wipes nothing.
    fn reset_confirm(&self, req: &Request) -> Result<Response, Fail> {
        reset_allowed(self.on_stick())?;
        let erase = erase_archive_ok(req);
        let pw = password_field(req)?;
        self.check_password(&pw)?;
        if !erase {
            keep_refusal(pool::opens_after_keep(), archive::opens_after_keep())?;
        }
        // Review S4: the disks erased are those connected now, named in
        // the answer for the last warning; the token holds that plan.
        let plan = if erase { reset_plan()? } else { None };
        let (erases, missing) = plan.as_deref().map(pool::plan_names).unwrap_or_default();
        let binding = reset_binding(erase, plan.as_deref());
        let token = lock(&self.confirms)
            .issue(RESET_CONFIRM_ID, binding)
            .ok_or_else(|| Fail::new("internal", "The confirmation could not be prepared."))?;
        // The last screen asks how (ADR 0097) and says how long each takes.
        let safe_seconds = plan
            .as_deref()
            .and_then(pool::safe_delete_secs)
            .map(|s| s.saturating_add(index_overwrite_secs()));
        let encrypted = pool::record().is_some_and(|r| r.encrypted);
        Ok(Response::json(
            200,
            &json!({"confirm": token, "erase_archive": erase, "erases": erases, "missing": missing,
                    "safe_seconds": safe_seconds, "encrypted": encrypted}),
        ))
    }

    /// `POST reset`: "Delete everything and start over" (owner 2026-10-24).
    /// Only with the admin password (same back-off as sign-in), never while
    /// an archive job runs. Deletes the archive's own files on the backup
    /// disk and erases the index on the stick; the stick is then at first
    /// start. Nothing else is touched.
    ///
    /// `"way"` (ADR 0097): `"safe"` writes over the archive's disks and an
    /// index without a password, which takes hours; `"quick"` (also when not
    /// said) empties them. Only an archive that is erased has a safe way.
    ///
    /// A job (`reset`, 202).
    /// The console is signed out at once; `lock.state` is `setup` when the
    /// job is `done`, and the job's message says what happened on the disk.
    fn reset(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        reset_allowed(self.on_stick())?;
        // Owner decision 2026-12-21: the archive is erased only when the
        // person chose that; any other request (an older client too) keeps it.
        let erase = erase_archive_ok(req);
        let way = erase_way(&*body(req)?, erase)?;
        let pw = password_field(req)?;
        self.check_password(&pw)?;
        if !erase {
            keep_refusal(pool::opens_after_keep(), archive::opens_after_keep())?;
        }
        // Review S4: the plan as connected now must be the one the last
        // warning named (the token is bound to it); the job checks it once
        // more after closing the pool.
        let plan = if erase { reset_plan()? } else { None };
        let want = reset_binding(erase, plan.as_deref());
        let bound = plan.as_deref().map(pool::plan_binding);
        if self.require_reset_confirm {
            // The password was checked in this same request; the format also
            // needs the single-use "last chance" token (review S1).
            let given = field(&*body(req)?, "confirm")
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            if !lock(&self.confirms).take(RESET_CONFIRM_ID, &want, &given) {
                return Err(Fail::new(
                    "reset.confirm",
                    "Please confirm the last warning again, then try once more.",
                ));
            }
        }
        let job = Job::start("reset", "deleting", "Deleting the archive…", Some(0));
        let answer = job.json();
        {
            // Check and take the job slot under one lock (two requests at once).
            let mut slot = lock(&self.archive_job);
            if Job::running(&slot) {
                return Err(Fail::new(
                    "archive.busy",
                    "The archive is being created. Cancel that first.",
                ));
            }
            *slot = Some(job);
        }
        eprintln!("alpd: reset requested (password checked)");
        *lock(&self.console) = Console::default();
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let mut what = String::new();
            let res = me.drive("reset", |say| {
                // First: it asks a move to stop too.
                secret::shut().map_err(|e| job::End::failed(archive::CODE_RESET, "deleting", e))?;
                if !importjob::stop(IMPORT_STOP) || !export::stop(IMPORT_STOP) {
                    return Err(job::End::failed(
                        archive::CODE_RESET,
                        "deleting",
                        "an import or export did not stop; nothing was deleted",
                    ));
                }
                what = (me.wipe)(bound.as_deref(), way, say)
                    .map_err(|f| job::End::failed(archive::CODE_RESET, "erasing", f.message))?;
                Ok(())
            });
            let restart = restart_after_reset(&res, me.require_index);
            if res.is_ok() {
                eprintln!("alpd: reset done: {what}");
                me.recovery.forget();
                *lock(&me.room) = Room::Enough;
                lock(&me.immich).look_again();
                // The file is gone; what is in memory must not write the
                // old preferences back before the restart.
                {
                    let _write = lock(&PREFS_WRITE);
                    *lock(&me.prefs) = prefs::Prefs::default();
                }
                let mut message = format!("Done: {what}.");
                if restart {
                    // Still `running` meanwhile, so the screen and the web
                    // console stay on the reset page with what happened on
                    // the backup disk, and nothing new starts (`resetting`).
                    if let Some(j) = lock(&me.archive_job).as_mut() {
                        j.step = "restarting".into();
                        j.percent = Some(100);
                        j.message = format!("{message} The computer restarts in a few seconds.");
                        j.moved = Instant::now();
                    }
                    std::thread::sleep(RESET_RESTART_PAUSE);
                    match me.power_refusal() {
                        None => {
                            eprintln!("alpd: restarting after the reset");
                            message.push_str(" The computer restarts now.");
                            me.start_power(true, RESET_RESTART);
                        }
                        Some(f) => {
                            eprintln!("alpd: no restart after the reset: {}", f.message);
                            message =
                                format!("{message} The computer was not restarted: {}", f.message);
                        }
                    }
                }
                if let Some(j) = lock(&me.archive_job).as_mut() {
                    j.message = message;
                }
            }
            me.finish(&res);
        });
        Ok(Response::json(202, &json!({"job": answer})))
    }

    /// `POST archive/cancel`: ask the running creation to stop. It stops
    /// at its next check (within about a second while writing) and removes
    /// only its own `archive.alp.partial`. Never waits for it.
    fn archive_cancel(&self) -> Result<Response, Fail> {
        let mut g = lock(&self.archive_job);
        match g.as_mut() {
            Some(j) if j.state == "running" && j.can_stop() => {
                j.cancel.store(true, Ordering::Relaxed);
                j.state = "cancelling";
                j.message = "Stopping…".into();
                eprintln!("{} {}: cancel requested", job::LOG_PREFIX, j.id);
                Ok(Response::json(202, &json!({"job": j.json()})))
            }
            Some(j) if j.state == "cancelling" => {
                Ok(Response::json(202, &json!({"job": j.json()})))
            }
            Some(j) if j.state == "running" => Err(Fail::new(
                "archive.busy",
                if j.id == "disk.prepare" || j.whole {
                    "Preparing a disk cannot be stopped; it takes about a minute."
                } else if j.id == "disk.format" {
                    "Formatting a disk cannot be stopped; it takes about a minute."
                } else {
                    "Opening an archive cannot be stopped; it takes only a moment."
                },
            )),
            _ => Err(Fail::new(
                "archive.not_creating",
                "No archive is being created.",
            )),
        }
    }

    fn archive_recover(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let partuuid = field(&b, "partuuid")?
            .as_str()
            .ok_or_else(|| Fail::new("request.json", "\"partuuid\" must be text."))?
            .to_string();
        // Level 3 (ADR 0016): the ALP password of the stick the archive was
        // made with, instead of a recovery code.
        let alp_pw = b
            .get("alp_password")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| zeroize::Zeroizing::new(s.to_string()));
        let typed = zeroize::Zeroizing::new(match &alp_pw {
            Some(_) => String::new(),
            None => field(&b, "recovery_key")?
                .as_str()
                .ok_or_else(|| Fail::new("request.json", "\"recovery_key\" must be text."))?
                .to_string(),
        });
        let passphrase = zeroize::Zeroizing::new(
            b.get("passphrase")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        );
        self.password_wait()?;
        let key = match &alp_pw {
            Some(p) => {
                index::check_password(p)?;
                RecoveryInput::Password(p.clone())
            }
            None => recovery_input(&typed, &passphrase)?,
        };
        if archive_set_up() {
            return Err(Fail::new(
                "archive.exists",
                "An archive is already set up with this stick.",
            ));
        }
        if !archive::partitions().iter().any(|p| p.partuuid == partuuid) {
            return Err(Fail::new(
                "archive.not_found",
                "This place is not on this computer any more.",
            ));
        }
        let job = Job::start(
            "archive.recover",
            "checking",
            "Checking the recovery key…",
            Some(0),
        );
        {
            let mut j = lock(&self.archive_job);
            if Job::running(&j) {
                return Err(Fail::new("archive.busy", "The archive is busy."));
            }
            *j = Some(job.clone());
        }
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let mut say = |u: &job::Update| {
                if let Some(j) = lock(&me.archive_job).as_mut() {
                    j.apply(u);
                }
            };
            let res = job::caught(|| match &key {
                RecoveryInput::Legacy(k) => archive::recover(&partuuid, k, &mut say),
                RecoveryInput::Secret(s) => recovery::open(&partuuid, s, &mut say),
                RecoveryInput::Password(p) => {
                    archive::recover_with_password(&partuuid, p, &mut say)
                }
            })
            .unwrap_or_else(|| Err(FELL.into()));
            if res.is_ok() {
                // Not under the job lock: `GET state` must never wait.
                systemctl(&["start", "alp-live-archive.service"]);
                systemctl(&["start", "--no-block", immich::UNIT]);
            }
            let mut j = lock(&me.archive_job);
            match res {
                Ok(()) => {
                    if let Some(j) = j.as_mut() {
                        j.state = "done";
                    }
                }
                Err(e) => {
                    if e == archive::RECOVERY_WRONG || e == archive::PASSWORD_WRONG {
                        // Wrong words or password count like wrong passwords.
                        lock(&me.tries).failed();
                    }
                    let f = if [
                        archive::RECOVERY_WRONG,
                        archive::PASSWORD_WRONG,
                        archive::PASSWORD_NONE,
                        archive::RECOVERY_NEEDS_WORDS,
                        archive::RECOVERY_NEEDS_KEY,
                        archive::RECOVERY_NONE,
                    ]
                    .contains(&e.as_str())
                    {
                        Fail::new("recovery.wrong", e)
                    } else if e == recovery::NOT_READY {
                        recovery_fail(&e)
                    } else {
                        eprintln!("alpd: archive recover failed: {e}");
                        Fail::new(
                            "archive.failed",
                            format!(
                                "ALP-OS could not open this archive ({e}). Nothing was changed on it."
                            ),
                        )
                    };
                    if let Some(j) = j.as_mut() {
                        j.state = "failed";
                        j.message = f.message.clone();
                        j.error = Some(f);
                    }
                }
            }
        });
        Ok(Response::json(202, &json!({"job": job.json()})))
    }

    /// `POST phone/pair` (T14, T23): always the addresses to type, the
    /// family email, a password for one phone (`serial`: the phone approved
    /// a moment ago), and why phones cannot sign in yet when they cannot.
    fn pair(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let typed = match b.get("password") {
            None | Some(Value::Null) => None,
            Some(Value::String(p)) => Some(zeroize::Zeroizing::new(p.clone())),
            Some(_) => return Err(Fail::new("request.json", "\"password\" must be text.")),
        };
        if let Some(pw) = &typed {
            self.check_password(pw)?;
        }
        let ports = live::ports();
        let (address, urls, unusable) = phone_addresses(&ports);
        let paused = *lock(&self.room) != Room::Enough;
        let st = if paused {
            immich::State::Off
        } else {
            immich::state()
        };
        let mut family_ready = immich::family_ready();
        if st == immich::State::Ready && !family_ready && index::is_open() {
            match self.family.apply() {
                Ok(()) => {
                    family_ready = true;
                    *lock(&self.family.pending) = false;
                }
                Err(e) => eprintln!("alpd: family account not changed: {}", e.message),
            }
        }
        // Every phone has its own random password (ADR 0073), never the
        // ALP-OS Password. With `serial`: that of the phone just approved.
        // Else one that lets the next phone in, once.
        let phone_pw = if family_ready {
            let own = b["serial"]
                .as_str()
                .and_then(|s| lock(&self.pairing).password_of(s));
            Some(own.map_or_else(phonelogin::offer, Ok)?)
        } else {
            None
        };
        let waiting_for_worker = *lock(&self.family.pending);
        let (word, reason): (&str, Option<String>) = match &st {
            _ if paused => (
                "paused",
                Some("There is no room left, so phones cannot save photos now. Make room or use a bigger disk.".into()),
            ),
            immich::State::Off if !archive_set_up() => (
                "off",
                Some("Set up the archive first; your photos are kept there.".into()),
            ),
            immich::State::Off => (
                "off",
                Some("The archive is not open. Plug in the backup disk and wait a moment.".into()),
            ),
            immich::State::Starting => {
                let secs = lock(&self.immich)
                    .starting_since
                    .map_or(0, |t| t.elapsed().as_secs());
                (
                    "starting",
                    Some(format!(
                        "The photo service is still starting. {}",
                        immich::detail(secs)
                    )),
                )
            }
            immich::State::Failed(m) => ("failed", Some(m.clone())),
            immich::State::Ready if !family_ready && waiting_for_worker => (
                "ready",
                Some("Getting the family account ready. Please wait a moment.".into()),
            ),
            immich::State::Ready if !family_ready => (
                "ready",
                Some("Getting the phone password ready. Please wait a moment.".into()),
            ),
            immich::State::Ready => ("ready", None),
        };
        let needs_password = false;
        let reason = if unusable {
            Some(UNUSABLE_ADDRESS.to_string())
        } else if address.is_none() {
            Some(
                "ALP-OS is not on your home network yet. Connect a cable or Wi-Fi first."
                    .to_string(),
            )
        } else {
            reason
        };
        lock(&self.immich).look_again();
        // The certificate nginx sends must name the addresses the phone uses
        // (0.2.5 field report): otherwise no QR, and the screen says why.
        // Checked even while the gallery starts: the QR (the address) is
        // shown at once when the address and its certificate are right
        // (0.2.89 setup: the phone step does not wait for the gallery).
        let cert_err = if address.is_some() && index::is_open() {
            immich::certificate_for(&live::addresses(&ports))
                .err()
                .map(|e| e.message)
        } else {
            None
        };
        let qr_ok = address.is_some() && cert_err.is_none();
        let reason = reason.or(cert_err);
        let ready = reason.is_none();
        // No chain behind the scenes any more: the owner got a chain code he
        // never asked for (2026-10-30). A chain starts only from Settings.
        let strict = pairing::strict();
        let url = address
            .as_deref()
            .map(|a| immich_app_url(&server_url(a), strict));
        let urls: Vec<String> = urls.iter().map(|u| immich_app_url(u, strict)).collect();
        let cert_url = address.as_deref().map(|a| format!("http://{a}/"));
        Ok(Response::json(
            200,
            &json!({
                "ready": ready, "needs_password": needs_password,
                "server_url": url, "addresses": urls,
                "email": immich::FAMILY_EMAIL,
                "password": phone_pw.as_ref().map(|p| p.as_str()),
                "uses_main_password": false,
                "immich": {"state": word, "reason": reason},
                "qr_text": url.as_deref().filter(|_| qr_ok),
                "qr_svg": url.as_deref().filter(|_| qr_ok).map(qr::svg),
                "certificate_sha256": immich::certificate_sha256(),
                "certificate_url": cert_url,
                "certificate_qr_svg": cert_url.as_deref().map(qr::svg),
            }),
        ))
    }

    /// `POST phone/login`: a phone's sign-in to the gallery, which nginx
    /// sends here instead of to the photo service (ADR 0073). The phone's
    /// own password is checked, then alpd signs it in to the family account
    /// and hands on the photo service's answer. Errors have the photo
    /// service's shape: its app reads them.
    fn phone_login(&self, req: &Request, post: bool) -> Response {
        let say = |status: u16, error: &str, message: &str| {
            Response::json(
                status,
                &json!({"message": message, "error": error, "statusCode": status}),
            )
        };
        let wrong = || say(401, "Unauthorized", "Incorrect email or password");
        if !post {
            return say(405, "Method Not Allowed", "Not allowed here.");
        }
        let Some(b) = req.json() else {
            return say(400, "Bad Request", "Send an email address and a password.");
        };
        // Another phone's sign-in may be setting the account's password right
        // now: "not ready" is over when it is done.
        static REPAIRS: Mutex<u64> = Mutex::new(0);
        let repairs = *lock(&REPAIRS);
        if !immich::family_ready() {
            return say(
                503,
                "Service Unavailable",
                "ALP-OS is starting its photo service. Please try again in a few minutes.",
            );
        }
        let text = |k: &str| b[k].as_str().unwrap_or("").trim();
        if !text("email").eq_ignore_ascii_case(immich::FAMILY_EMAIL) {
            return wrong();
        }
        let head = |k: &str| req.header(k).unwrap_or("").to_string();
        let phone = phonelogin::Phone {
            serial: Some(head("x-alp-serial")).filter(|s| !s.is_empty()),
            address: head("x-real-ip"),
            model: head("devicemodel"),
        };
        let headers: Vec<String> = PHONE_HEADERS
            .iter()
            .filter_map(|k| Some(format!("{k}: {}", req.header(k)?)))
            .collect();
        let answer = phonelogin::sign_in(&phone, text("password"), || {
            let r = match immich::sign_in_phone(&headers) {
                // Not the phone's fault: the family account's own password
                // is not the one we know. Set it, then once more.
                Ok(r) if r.status == 401 => {
                    // One phone at a time, and only if none did it since.
                    let mut done = lock(&REPAIRS);
                    let set = if *done == repairs {
                        immich::family_not_ready();
                        self.family.apply().map(|()| *done += 1)
                    } else {
                        Ok(())
                    };
                    drop(done);
                    set.and_then(|()| immich::sign_in_phone(&headers))
                }
                r => r,
            };
            let token = r
                .as_ref()
                .ok()
                .filter(|r| (200..300).contains(&r.status))
                .and_then(|r| Some(r.json()?["accessToken"].as_str()?.to_string()))
                .map(zeroize::Zeroizing::new);
            (r, token)
        });
        match answer {
            None => {
                eprintln!("alpd: phone: a sign-in with a wrong password was refused");
                wrong()
            }
            Some(Ok(r)) if r.status != 401 => {
                lock(&self.immich).look_again();
                let cookies = r.headers.iter().filter(|(k, _)| k == "set-cookie");
                Response {
                    status: r.status,
                    content_type: "application/json",
                    headers: cookies.map(|(_, v)| ("Set-Cookie", v.clone())).collect(),
                    body: r.body.clone(),
                }
            }
            Some(r) => {
                let why = r.map_or_else(|e| e.key.to_string(), |r| r.status.to_string());
                eprintln!("alpd: phone: the photo service did not sign a phone in ({why})");
                say(
                    503,
                    "Service Unavailable",
                    "The photo service is not ready. Please try again in a few minutes.",
                )
            }
        }
    }

    /// `POST power/off` (T15): an ordered shutdown done by alpd itself,
    /// every step with a time limit, then the system's own power-off, with
    /// a forced one if the computer is still on 90 s later.
    fn power_off(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let scheduled = b.get("scheduled").and_then(Value::as_bool) == Some(true);
        if scheduled
            && let Some(why) = reboot_schedule::skip_reason(&self.busy_for_restart())
                .or_else(|| self.scheduled_not_due())
        {
            // Said in the log (owner): the next time of the schedule tries again.
            eprintln!("alpd: scheduled restart skipped: {why}");
            return Err(Fail::new(
                "power.scheduled_skipped",
                format!("The scheduled restart was skipped: {why}."),
            ));
        }
        if scheduled {
            eprintln!("alpd: scheduled restart: restarting now");
        }
        let restart = scheduled || b.get("restart").and_then(Value::as_bool).unwrap_or(false);
        // Anyone at the screen may restart; only a signed-in console or
        // root (the timer) makes it open the archive by itself (crypto
        // review 2026-12-22). Checked here: power/off needs no sign-in.
        let proven = self.console_open(req, false) || root_call(req, reboot_schedule::root_token());
        let open = if proven {
            OpenAfter::Itself
        } else {
            OpenAfter::Password
        };
        if restart && !proven {
            eprintln!("alpd: restart asked without sign-in: the password is asked after it");
        }
        Ok(Response::json(
            202,
            &json!({"job": self.start_power(restart, open)}),
        ))
    }

    /// Why the timer fired without a restart being due (ADR 0053), or None:
    /// then the scheduled time is noted and the restart goes on.
    fn scheduled_not_due(&self) -> Option<String> {
        let p = lock(&self.prefs).clone();
        let Some(s) = &p.reboot else {
            return Some("no restart is scheduled".into());
        };
        reboot_schedule::gate(
            s,
            clock::now(),
            reboot_schedule::uptime_secs(),
            reboot_schedule::local_in(p.time_zone.as_deref()),
            &self.prefs_file.with_file_name(reboot_schedule::DONE_FILE),
        )
        .err()
    }

    /// What would make a scheduled restart wait (ADR 0053).
    fn busy_for_restart(&self) -> reboot_schedule::Busy {
        let archive_job = {
            let g = lock(&self.archive_job);
            if Job::running(&g) {
                g.as_ref().map(|j| j.id)
            } else {
                None
            }
        };
        reboot_schedule::Busy {
            setup_unfinished: self.require_index && !archive::setup_done(),
            archive_job,
            install: live_install::running() || live_target::unfinished(),
            update: Job::running(&lock(&self.update).job),
            encrypting: index::encrypting(),
            copying: Self::copying() || immich_restore::working(),
            power: lock(&self.power_job).is_some(),
        }
    }

    /// An install that takes the open archive along closes it: not while
    /// files are copied or a job works on it.
    fn free_to_keep(&self, b: &Value) -> Result<(), Fail> {
        if b["keep_archive"].as_bool() != Some(true) {
            return Ok(());
        }
        match reboot_schedule::skip_reason(&self.busy_for_restart()) {
            None => Ok(()),
            Some(why) => {
                eprintln!("alpd: install: the archive is in use: {why}");
                Err(Fail::new(
                    "install.keep_busy",
                    "ALP-OS is still working on your files. Wait until it is done, then try again.",
                ))
            }
        }
    }

    /// Start the power job (`power.restart` or `power.off`) unless one runs
    /// already; answers the running job. Also used after a reset.
    fn start_power(self: &Arc<Self>, restart: bool, open: OpenAfter) -> Value {
        let mut pj = lock(&self.power_job);
        if let Some(j) = pj.as_ref() {
            return j.json();
        }
        let id = if restart {
            "power.restart"
        } else {
            "power.off"
        };
        let job = Job::start(id, "immich", "Stopping the photo service…", Some(10));
        let answer = job.json();
        *pj = Some(job);
        drop(pj);
        if let Some(j) = lock(&self.archive_job).as_ref() {
            j.cancel.store(true, Ordering::SeqCst);
        }
        let me = Arc::clone(self);
        std::thread::spawn(move || me.shut_down(restart, open));
        answer
    }

    /// Does ALP-OS run from the USB stick? From the hardware check, or
    /// asked now while that has not answered yet (`None`: not known).
    fn on_stick(&self) -> Option<bool> {
        let known = lock(&self.hardware)["on_stick"].as_bool();
        known.or_else(|| hardware_json()["on_stick"].as_bool())
    }

    /// Why the computer must not restart or turn off now, if so: asked
    /// for `POST power/off` and for the restart after a reset.
    fn power_refusal(&self) -> Option<Fail> {
        if index::encrypting() {
            return Some(Fail::new(
                "encrypt.running",
                "ALP-OS is being encrypted. Shut down the system when it is done, or the next start goes on with it.",
            ));
        }
        // Half a system on the new disk starts nothing.
        if live_install::running() || live_target::unfinished() {
            return Some(Fail::new(
                "install.busy",
                "ALP-OS is being installed. Shut down the system when it is finished.",
            ));
        }
        // A version half written is only thrown away, but the person
        // would have to download it again.
        if lock(&self.update)
            .job
            .as_ref()
            .is_some_and(|j| j.id == "update.apply" && j.state == "running")
        {
            return Some(Fail::new(
                "update.running",
                "A new version is being written. Shut down the system when it is done.",
            ));
        }
        None
    }

    /// A reset still runs (it erases the stick, or waits for its restart),
    /// or the computer is restarting or turning off.
    fn resetting(&self) -> bool {
        lock(&self.power_job).is_some() || {
            let g = lock(&self.archive_job);
            Job::running(&g) && g.as_ref().is_some_and(|j| j.id == "reset")
        }
    }

    fn power_step(&self, step: &str, message: &str, percent: u8) {
        if let Some(j) = lock(&self.power_job).as_mut() {
            j.step = step.into();
            j.message = message.into();
            j.percent = Some(percent);
            j.moved = Instant::now();
        }
    }

    fn shut_down(&self, restart: bool, open: OpenAfter) {
        // ADR 0053: a planned restart opens the archive once by itself. The
        // restart slot's key is read now, while the index is still open; the
        // one-time slot is made at the end, after everything is closed. Not
        // after an install (the next start is another disk).
        let auth = if restart_arms(
            restart,
            open,
            self.require_index,
            live_target::active() || live_install::installed_disk().is_some(),
        ) {
            index::restart_auth()
        } else {
            None
        };
        let encrypted = self.require_index && index::configured().is_some() && !index::plain();
        let mut log = Vec::new();
        let mut step = |me: &Self, name: &str, message: &str, percent: u8, f: &dyn Fn() -> bool| {
            me.power_step(name, message, percent);
            let t = Instant::now();
            let ok = f();
            log.push(format!(
                "{name} {}s {}",
                t.elapsed().as_secs(),
                if ok { "ok" } else { "not done" }
            ));
            if !ok {
                me.power_step(
                    name,
                    &format!(
                        "{} did not finish in time; going on.",
                        message.trim_end_matches('…')
                    ),
                    percent,
                );
            }
        };
        let stop = |unit: &str, secs: u64| bounded("systemctl", &["stop", unit], secs);
        // An import ends after the file it copies now; it goes on later.
        if !importjob::stop(IMPORT_STOP) {
            eprintln!("alpd: import: still copying at the end");
        }
        if !export::stop(IMPORT_STOP) {
            eprintln!("alpd: export: still copying at the end");
        }
        if let Err(e) = secret::shut() {
            eprintln!("alpd: secret folder: still open at the end: {e}");
        }
        // Photos came in since the last backup of the gallery's database:
        // one more, so that a new stick can bring the gallery back.
        step(self, "immich", "Stopping the photo service…", 10, &|| {
            if !immich_restore::backup_now(Duration::from_secs(30)) {
                eprintln!("alpd: gallery: no new backup of its database before turning off");
            }
            stop_gallery()
        });
        step(
            self,
            "archive",
            "Closing the archive safely…",
            40,
            &close_archive,
        );
        step(self, "index", "Locking the index…", 70, &|| {
            let unit = stop("alp-live-index.service", 10);
            if unit && index::is_open() {
                bounded("alpctl", &["live", "index", "close"], 10);
            }
            unit && !index::is_open()
        });
        let armed_at = auth.as_ref().and_then(|k| match index::restart_arm(k) {
            Ok(()) => Some(Instant::now()),
            Err(e) => {
                eprintln!("alpd: planned-restart unlock not armed: {e}");
                None
            }
        });
        drop(auth);
        // After the ticket, so the next start's clock is not before it. A
        // failing stick must not keep the computer from turning off.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            clock::remember();
            let _ = tx.send(());
        });
        if rx.recv_timeout(Duration::from_secs(5)).is_err() {
            eprintln!("alpd: clock: the time was not kept (the stick did not answer)");
        }
        step(
            self,
            "saving",
            "Saving everything to the disks…",
            85,
            &|| bounded("sync", &[], 10),
        );
        if restart && encrypted {
            log.push(format!(
                "opens-by-itself {}",
                if armed_at.is_some() { "yes" } else { "no" }
            ));
        }
        let verb = if restart { "reboot" } else { "poweroff" };
        let line = format!("{} {verb}: {}", live::now_rfc3339(), log.join(", "));
        eprintln!("alpd: shutdown: {line}");
        // On the stick's ALP-REPORT drive, for the owner (no names, no secrets).
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(live::shutdown_log(&line));
        });
        if let Ok(Err(e)) = rx.recv_timeout(Duration::from_secs(5)) {
            eprintln!("alpd: shutdown log not saved: {e}");
        }
        self.power_step(
            "off",
            power_last_words(restart, armed_at.is_some(), encrypted),
            100,
        );
        // The 90 s start before the ask, and the ask itself ends within them:
        // a systemctl that hangs must not keep the watchdog from running
        // (audit K002-01).
        let asked = Instant::now();
        bounded("systemctl", &[verb], 90);
        // Watchdog: alpd is normally stopped by the shutdown before this
        // ends (then poweroff.target's own JobTimeoutSec forces it).
        std::thread::sleep(Duration::from_secs(90).saturating_sub(asked.elapsed()));
        eprintln!("alpd: still on 90 s after asking to {verb}; forcing it");
        let _ = bounded("sync", &[], 10);
        bounded("systemctl", &[verb, "--force"], 30);
        std::thread::sleep(Duration::from_secs(30));
        bounded("systemctl", &[verb, "--force", "--force"], 30);
        std::thread::sleep(Duration::from_secs(30));
        // Still here: every way failed. The one-time unlock goes (ADR 0053),
        // then the screen stops saying that the computer goes off, and it can
        // be asked again (audit K002-02).
        eprintln!("alpd: the computer is still on; {verb} failed");
        if armed_at.is_some() {
            match index::restart_disarm() {
                Ok(()) => {
                    eprintln!("alpd: the restart did not happen; planned-restart unlock removed")
                }
                Err(e) => eprintln!("alpd: planned-restart unlock not removed: {e}"),
            }
        }
        *lock(&self.power_job) = None;
    }

    fn chain_create(&self) -> Result<Response, Fail> {
        let c = self.chain.create(&live::now_rfc3339())?;
        Ok(Response::json(200, &code_json(&c)))
    }

    fn chain_join(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let words: Vec<String> = if let Some(t) = b.get("qr_text").and_then(Value::as_str) {
            chain::words_from_qr(t)?
        } else {
            field(&b, "words")?
                .as_array()
                .ok_or_else(|| Fail::new("request.json", "\"words\" must be a list."))?
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        };
        let wait = lock(&self.join_tries).wait();
        if wait > 0 {
            let mut f = Fail::new(
                "chain.wait",
                format!("Too many wrong codes. Please wait {wait} seconds, then try again."),
            );
            f.retry_after = Some(wait);
            return Err(f);
        }
        match self.chain.join(&words, &live::now_rfc3339()) {
            Ok(c) => {
                *lock(&self.join_tries) = Tries::default();
                Ok(Response::json(200, &json!({"chain_id": c.chain_id})))
            }
            Err(e) => {
                // A wrong checksum is what guessing looks like.
                if e.key == "chain.checksum" {
                    lock(&self.join_tries).failed();
                }
                Err(e)
            }
        }
    }
}

/// What `archive/recover` was given: an old 64-letter key (archives made
/// before 2026-10-24) or the secret of a 12- or 15-word code.
enum RecoveryInput {
    Legacy(zeroize::Zeroizing<String>),
    Secret(zeroize::Zeroizing<String>),
    /// Level 3 (ADR 0016): the ALP password the archive was used with.
    Password(zeroize::Zeroizing<String>),
}

/// Check a typed recovery code before any job starts: the old 64-letter
/// key first (its 8 dash-separated groups must not look like 8 words),
/// then 12 or 15 words (an 8-word chain code gets its own hint).
fn recovery_input(typed: &str, passphrase: &str) -> Result<RecoveryInput, Fail> {
    if let Some(k) = archive::normalize_recovery_key(typed) {
        return Ok(RecoveryInput::Legacy(zeroize::Zeroizing::new(k)));
    }
    let words = recovery::split_words(typed);
    if words.len() < 2 {
        return Err(Fail::new(
            "recovery.format",
            "There are 12 recovery words (15 on papers from versions before 0.3). Please check them.",
        ));
    }
    let code = recovery::parse(&words)?;
    if !passphrase.is_empty() {
        recovery::check_passphrase(passphrase)?;
    }
    Ok(RecoveryInput::Secret(code.unlock_secret(passphrase)))
}

fn recovery_expired() -> Fail {
    Fail::new(
        "recovery.expired",
        "The new words were not checked in time, so they were thrown away. Please make new ones; older words still work.",
    )
}

/// Is there an encryption that was cut off after the index was locked?
fn encrypt_goes_on(step: Option<&str>, plain: bool) -> bool {
    step.is_some() && !plain
}

/// The storage seam's answers as API errors.
fn recovery_fail(e: &str) -> Fail {
    if e == recovery::NOT_OPEN {
        not_open()
    } else if e == recovery::OLD_ARCHIVE {
        Fail::new("recovery.old_archive", e)
    } else if e == recovery::NOT_ENCRYPTED {
        Fail::new("recovery.not_encrypted", e)
    } else if e == recovery::NO_PENDING {
        Fail::new(
            "recovery.no_pending",
            "No new recovery words are waiting. Your current words still work.",
        )
    } else if e == recovery::OLD_LEFT {
        Fail::new("recovery.old_left", e)
    } else if let Some(names) = e.strip_prefix(recovery::DISK_MISSING) {
        Fail::new(
            "recovery.disk_missing",
            format!(
                "A disk of your archive is not connected or cannot be read: {names}. Connect it, then try again; if it is connected, restart the computer first. Nothing was changed, so recovery words you already had still work."
            ),
        )
    } else if e == recovery::NOT_READY {
        Fail::new(
            "recovery.not_ready",
            "Recovery words start working with the next ALP-OS storage update.",
        )
    } else {
        eprintln!("alpd: recovery code: {e}");
        Fail::new(
            "recovery.failed",
            "ALP-OS could not make recovery words. Please try again.",
        )
    }
}

fn server_url(address: &str) -> String {
    format!("https://{address}")
}

/// The address the stock Immich app uses: with "Allow the Immich app" on
/// (compatibility mode) plain HTTP on port 80, which nginx serves only in
/// that mode (owner 2026-12-12: local, less protected HTTP until the
/// ALPArchive app ships; the app does not trust the device's own
/// certificate). Strict mode keeps HTTPS.
fn immich_app_url(url: &str, strict: bool) -> String {
    match url.strip_prefix("https://") {
        Some(rest) if !strict => format!("http://{rest}"),
        _ => url.to_string(),
    }
}

fn no_wifi() -> Fail {
    Fail::new(
        "wifi.no_device",
        "This computer has no working Wi-Fi. You can plug in a network cable instead.",
    )
}

fn code_json(c: &chain::Code) -> Value {
    json!({"chain_id": c.chain_id, "words": *c.words, "qr_text": c.qr_text.as_str(),
           "qr_svg": qr::svg(&c.qr_text)})
}

fn candidates() -> Value {
    let all = archive::candidates();
    let mut list: Vec<Value> = all
        .iter()
        .map(|(p, v)| {
            let (usable, reason, code, free, has, dirty) = match v {
                Ok(pr) => (true, None, None, pr.free_bytes, pr.has_archive, pr.dirty),
                Err(why) => (false, Some(why.reason.clone()), Some(why.code), 0, false, false),
            };
            // The room the archive can grow into (ADR 0014; no size to choose).
            let max = if usable { archive::max_size(free) } else { 0 };
            let repair = usable && !has && dirty;
            let disk: Vec<_> = all.iter().filter(|(o, _)| o.disk == p.disk).collect();
            json!({
                "partuuid": p.partuuid, "name": p.name, "label": p.label, "fs": p.fs_type,
                "disk": p.disk, "disk_model": archive::disk_model(&p.disk),
                // The computer's own disk (ADR 0046, proposed), so the screen
                // can say so.
                "internal": !p.external,
                "disk_id": archive::disk_key(&p.disk),
                "size_bytes": p.size_bytes, "free_bytes": free,
                "usable": usable && !has, "reason": if has {
                    Some("This place already has an ALPArchive folder from another stick.".to_string())
                } else { reason },
                "code": code,
                "repair": repair,
                "note": if repair { Some(archive::REPAIR_NOTE) } else { None },
                "can_prepare": archive::preparable(&disk),
                "recommended": false,
                "default_size_bytes": max,
                "min_size_bytes": archive::MIN_BYTES, "max_size_bytes": max,
                "has_archive": has,
            })
        })
        .collect();
    list.sort_by_key(|c| {
        (
            !c["usable"].as_bool().unwrap_or(false),
            std::cmp::Reverse(c["free_bytes"].as_u64().unwrap_or(0)),
        )
    });
    if let Some(first) = list.first_mut().filter(|c| c["usable"] == true) {
        first["recommended"] = true.into();
    }
    json!({"candidates": list})
}

/// Everything "start over" deletes, in order: Immich stops, the archive's
/// own files on the backup disk are deleted (when it is ours and here),
/// then the index is erased. Stops at the first failure, before the index
/// is touched when the archive part fails.
/// What `disks/format` hands to the job.
pub(crate) struct FormatReq {
    disk_id: String,
    shown: Vec<String>,
    fs: format::Fs,
    label: String,
}

type FormatFn = fn(&FormatReq, job::Progress) -> Result<String, job::End>;
type ResetFn = fn(Option<&str>, Option<WipeMode>, job::Progress) -> Result<String, Fail>;
type CheckFn = fn(&str, &AtomicBool, job::Progress) -> Result<String, job::End>;

/// `os_erase: true` must come with a format of a disk that holds an
/// operating system (the client showed the red warning).
fn os_erase_allowed(warnings: &[&str], b: &Value) -> Result<(), Fail> {
    if format::needs_os_confirm(warnings)
        && b.get("os_erase").and_then(Value::as_bool) != Some(true)
    {
        return Err(Fail::new(
            "format.os_confirm",
            "This disk holds an operating system. Confirm the red warning to erase it.",
        ));
    }
    Ok(())
}

fn format_disk(r: &FormatReq, say: job::Progress) -> Result<String, job::End> {
    format::format(&r.disk_id, &r.shown, r.fs, &r.label, say).map(|m| m.describe().to_string())
}

fn busy() -> Fail {
    Fail::new(
        "archive.busy",
        "Something is being done with a disk; wait until it is finished.",
    )
}

/// `disk_id` and `partuuids` of a disks/… request.
/// Model and size of the disk `disk_id`, for the event log ("" and 0 when
/// it is gone or in unit tests).
fn disk_facts(disk_id: &str) -> (String, u64) {
    let Some(name) = archive::disk_of_id(disk_id) else {
        return (String::new(), 0);
    };
    let r = alp_hw::inspect::inspect(&alp_hw::inspect::Roots::system());
    r.disks
        .iter()
        .find(|d| d.id.0 == name)
        .map_or((String::new(), 0), |d| (d.model.clone(), d.size_bytes))
}

/// The stick (ADR 0022), or a disk Live may not change here.
fn disk_locked() -> Fail {
    Fail::new(
        "disk.locked",
        "This is the computer's own disk (or the ALP-OS USB stick). ALP-OS never changes it, to keep what is on it safe.",
    )
    .with_code(disks::CODE_LOCKED)
}

/// A text field of a request body.
fn text_field(b: &Value, name: &str) -> Result<String, Fail> {
    field(b, name)?
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| Fail::new("request.json", format!("\"{name}\" must be text.")))
}

fn disk_and_parts(b: &Value) -> Result<(String, Vec<String>), Fail> {
    let disk_id = field(b, "disk_id")?
        .as_str()
        .ok_or_else(|| Fail::new("request.json", "\"disk_id\" must be text."))?
        .to_string();
    let shown: Vec<String> = field(b, "partuuids")?
        .as_array()
        .and_then(|a| a.iter().map(|v| v.as_str().map(str::to_string)).collect())
        .ok_or_else(|| Fail::new("request.json", "\"partuuids\" must be a list of text."))?;
    Ok((disk_id, shown))
}

fn format_refusal(r: archive::PrepareRefusal) -> Fail {
    match r {
        archive::PrepareRefusal::NotFound => Fail::new(
            "disk.not_found",
            "This disk is not plugged in any more. Look at the list of disks again.",
        ),
        archive::PrepareRefusal::Changed => Fail::new(
            "disk.changed",
            "What is on this disk changed. Look at the list of disks again.",
        ),
        archive::PrepareRefusal::Refused(m) => {
            Fail::new("disk.refused", m).with_code(format::CODE_NO_FORMAT)
        }
    }
}

/// The photo disks Start over would erase now (review S4), or why it
/// cannot (nothing deleted). `None` without a pool.
fn reset_plan() -> Result<Option<Vec<pool::MemberAt>>, Fail> {
    pool::reset_plan_now().map_err(|e| {
        Fail::new(
            "reset.disks",
            format!("Start over cannot erase your photo disks: {e}. Nothing was deleted."),
        )
    })
}

/// `done` of `total` in percent, never above 100 (pure).
fn share(done: u64, total: u64) -> u8 {
    u8::try_from((u128::from(done) * 100 / u128::from(total.max(1))).min(100)).unwrap_or(100)
}

/// How `POST reset` erases the archive (pure): `None` when it is kept.
fn erase_way(b: &Value, erase: bool) -> Result<Option<WipeMode>, Fail> {
    let way = match b.get("way").map(Value::as_str) {
        None | Some(Some("quick")) => WipeMode::Quick,
        Some(Some("safe")) if erase => WipeMode::Secure,
        _ => {
            return Err(Fail::new(
                "request.json",
                "\"way\" must be \"quick\", or \"safe\" when the archive is erased.",
            ));
        }
    };
    Ok(erase.then_some(way))
}

/// Seconds a safe delete needs for the index on the stick, guessed at half
/// the speed of a common stick: it is in use, so nothing is measured.
fn index_overwrite_secs() -> u64 {
    match index::overwrite_bytes() {
        0 => 0,
        n => alp_live::wipe::estimate_secs(n, STICK_BPS),
    }
}

/// Bytes a second a common stick writes for long.
const STICK_BPS: u64 = 30_000_000;

/// `bound`: the disk plan confirmed. `way`: the archive is erased too, and
/// how; `None` keeps it.
fn reset_everything(
    bound: Option<&str>,
    way: Option<WipeMode>,
    say: job::Progress,
) -> Result<String, Fail> {
    let failed = |e: String| {
        Fail::new(
            "reset.failed",
            format!(
                "ALP-OS could not delete everything: {e}. Nothing more was deleted; please try again."
            ),
        )
    };
    systemctl(&["stop", immich::UNIT]);
    // The image store's bind of the pool's @immich/store holds the pool
    // (as at shutdown).
    systemctl(&["stop", immich::IMAGES_UNIT]);
    systemctl(&["stop", "alp-live-archive.service"]);
    // A pool (disks erased by ALP-OS, owner report 0.2.93): each disk
    // becomes an empty exFAT disk; its record goes only then. The screen
    // named the disks and said their photos are deleted (`erase_archive`).
    // Kept (owner decision 2026-12-21, the default): only forgotten, its
    // disks are never written.
    //
    // The job's percentage: the disks' part, then the stick's.
    let mode = match way {
        Some(m) => {
            index::ask_safe(m == WipeMode::Secure).map_err(failed)?;
            m
        }
        // The archive went in a safe delete that stopped before the stick.
        None if pool::record().is_none() && index::safe_asked() => WipeMode::Secure,
        None => WipeMode::Quick,
    };
    let safe = mode == WipeMode::Secure;
    let stick = match mode {
        WipeMode::Secure => index::overwrite_bytes(),
        WipeMode::Quick => 0,
    };
    let mut at = 0u8;
    let mut on_disks = 0u64;
    let mut disks_say = |u: &job::Update| {
        let mut u = u.clone();
        if let (Some(done), Some(total)) = (u.done_bytes, u.total_bytes) {
            // The stick is written over after the disks.
            on_disks = total;
            u.total_bytes = Some(total.saturating_add(stick));
            u.percent = share(done, total.saturating_add(stick));
        } else if safe {
            // Hours are in the bytes; the short steps between do not count.
            u.percent = at;
        }
        at = at.max(u.percent);
        u.percent = at;
        say(&u);
    };
    let disks = match way {
        Some(mode) => pool::start_over(bound, mode, &mut disks_say),
        None => pool::forget(&mut disks_say),
    }
    .map_err(failed)?;
    let erase = way.is_some();
    let folder = archive::record().is_some();
    let what = archive::reset(erase).map_err(|e| match &disks {
        // Review N3: never "nothing was deleted" after the disks were.
        Some(d) if erase => Fail::new(
            "reset.failed",
            format!(
                "ALP-OS could not delete everything: {e}. Already done: {d}. Please try again."
            ),
        ),
        _ => failed(e),
    })?;
    // The pool was erased or forgotten before the stick (said if the
    // stick then fails).
    let disks_erased = disks.is_some();
    let what = match disks {
        Some(d) if folder => format!("{d}; {what}"),
        Some(d) => d,
        None => what,
    };
    let from = if safe { at } else { at.clamp(10, 95) };
    say(&job::Update::step("erasing", "Erasing the stick…", from));
    // A typed password's key work still runs for a moment and writes the
    // maintenance login again: it ends first, and later work finds no index
    // to check its password against (T-LIVE-04: admin.pwd came back).
    let _change = lock(&PASSWORD_CHANGE);
    systemctl(&["stop", "alp-live-index.service"]);
    let how = index::reset(mode, &mut |done, total, speed| {
        // Only a safe delete tells of its progress: the rest is done at once.
        let (done, total) = (
            done.saturating_add(on_disks),
            total.saturating_add(on_disks),
        );
        let mut u = job::Update::step(
            "overwriting",
            "Writing over the stick…",
            share(done, total).clamp(from.min(99), 99),
        );
        u.done_bytes = Some(done);
        u.total_bytes = Some(total);
        u.bytes_per_second = Some(speed);
        say(&u);
    });
    // Once the index is forgotten (its config is gone), the rest of the old
    // setup goes too, also when erasing it stopped part-way (the next setup
    // finishes that): a start that asks for a password nobody has, or that
    // skips setup, must never follow (owner's 0.2.89 report).
    let forgotten = index::configured().is_none();
    let forget = forgotten.then(archive::forget_first_setup);
    reset_outcome(&what, disks_erased, how, forgotten, forget)
}

/// The end of a reset, after the archive part. Pure. `index`: what the
/// stick's reset said; `forgotten`: no config names an index any more;
/// `forget`: removing the old setup's other files (tried only then).
///
/// - Config still there: nothing was erased on the stick and its password
///   still works, so a failure can be tried again.
/// - Config gone: the stick is at first setup whatever happens now (the
///   password cannot be checked any more, so "try again" is impossible).
///   An erase that stopped part-way is finished by the next setup: done,
///   said in the result, and the computer restarts. Only files of the old
///   setup that cannot be removed fail the job (review S3).
/// - The method actually used goes into the result (review W3).
fn reset_outcome(
    what: &str,
    disks_erased: bool,
    index: Result<String, String>,
    forgotten: bool,
    forget: Option<Result<(), String>>,
) -> Result<String, Fail> {
    let failed = |m: String| Fail::new("reset.failed", m);
    match (index, forgotten, forget) {
        (_, true, Some(Err(f))) => Err(failed(format!(
            "ALP-OS could not delete everything: {f}. Restart the computer to set it up again; if this message comes back, write ALP-OS to the stick again."
        ))),
        (Ok(how), _, _) => Ok(format!("{what}; the stick: {how}")),
        (Err(e), true, _) => Ok(format!(
            "{what}; the stick is not fully erased yet ({e}): the next setup finishes erasing it first"
        )),
        // Review N3: the photo disks of a pool are erased before the
        // stick; a stick that fails after them must say so.
        (Err(e), false, _) if disks_erased => Err(failed(format!(
            "ALP-OS could not delete everything: {e}. Already done: {what}. Nothing more was deleted; please try again."
        ))),
        (Err(e), false, _) => Err(failed(format!(
            "ALP-OS could not delete everything: {e}. Nothing more was deleted; please try again."
        ))),
    }
}

fn reset_running() -> Fail {
    Fail::new(
        "reset.running",
        "ALP-OS is being deleted and then restarts. Please wait for the restart.",
    )
}

/// May "Delete everything" run? Pure. `on_stick`: ALP-OS runs from the
/// USB stick (`None`: not known).
///
/// An installed computer (or one not known to run from the stick): its
/// pool and record would stay, still open with the recovery words, and the
/// next setup could not finish (no key, no installer seed). The owner's
/// decision (0.2.89 report, option A): refused. The installer does not take
/// a disk that holds ALP-OS either, so nothing is advised instead.
///
/// A pool on the stick needs no flag any more (owner decision 2026-12-21):
/// without `erase_archive` it is kept ([`keep_refusal`]), with it erased.
fn reset_allowed(on_stick: Option<bool>) -> Result<(), Fail> {
    if on_stick != Some(true) {
        return Err(Fail::new(
            "reset.installed",
            "Start over works only while ALP-OS runs from the USB stick. An installed ALP-OS cannot be started over yet. Nothing was deleted.",
        ));
    }
    Ok(())
}

/// The person chose to erase the archive too: `"erase_archive": true`, or
/// the older name `"erase_disks": true` (a client that named the pool's
/// disks as erased). Absent or anything else: the archive is kept.
fn erase_archive_ok(req: &Request) -> bool {
    body(req).ok().is_some_and(|b| {
        // An explicit answer in the new field wins over the older name.
        match b.get("erase_archive").and_then(Value::as_bool) {
            Some(v) => v,
            None => b.get("erase_disks").and_then(Value::as_bool) == Some(true),
        }
    })
}

/// What a reset token is bound to (pure): an erase to the disk plan the
/// last warning named (review S4; the plain id without a pool), a keep to
/// its own value, so neither token can run the other.
fn reset_binding(erase: bool, plan: Option<&[pool::MemberAt]>) -> String {
    match (erase, plan) {
        (false, _) => RESET_KEEP_BINDING.to_string(),
        (true, Some(p)) => pool::plan_binding(p),
        (true, None) => RESET_CONFIRM_ID.to_string(),
    }
}

/// May Start over keep the archive (pure)? The stick's index goes, and with
/// it the key this stick held for the archive, so a kept encrypted archive
/// then opens only with what it carries itself: its recovery words (the
/// pool, the folder) or its password file (the folder). Refused, nothing
/// deleted:
/// - `reset.keep_unopenable` when it could never be opened again (a kept
///   archive nobody can open is a deleted one that still looks kept);
/// - `reset.keep_unknown` (review B1) when an encrypted archive is recorded
///   but could not be looked at (its disks not connected or not readable).
fn keep_refusal(pool: archive::KeepCheck, folder: archive::KeepCheck) -> Result<(), Fail> {
    use archive::KeepCheck::{Never, Unknown};
    if pool == Never || folder == Never {
        return Err(Fail::new(
            "reset.keep_unopenable",
            "Your archive is encrypted and has no recovery words yet, so after Start over nobody could open it again. Make your recovery words first (Settings), or choose to erase the archive too. Nothing was deleted.",
        ));
    }
    if pool == Unknown || folder == Unknown {
        return Err(Fail::new(
            "reset.keep_unknown",
            "ALP-OS cannot check that your encrypted archive will open again after Start over. Connect your photo disks first, or choose to erase the archive. Nothing was deleted.",
        ));
    }
    Ok(())
}

/// Restart the computer by itself after `POST reset`? Only when everything
/// was deleted (a failure stays on the screen with its reason, and Try
/// again is possible), and only on a real system (`real`: not the tests).
/// The restart starts a fresh screen, web page and alpd at first setup
/// (owner's 0.2.89 report: Start over did not restart).
fn restart_after_reset(res: &Result<(), job::End>, real: bool) -> bool {
    real && res.is_ok()
}

/// How long the finished reset's message ("Done: …", what happened on the
/// backup disk) stays on the screen before the restart starts.
const RESET_RESTART_PAUSE: Duration = Duration::from_secs(8);

/// How long an import may take to stop (it looks after every megabyte).
const IMPORT_STOP: Duration = Duration::from_secs(20);

/// Held while `password/setup` runs (see there).
static SETUP: Mutex<()> = Mutex::new(());

fn setup_busy() -> Fail {
    Fail::new(
        "setup.busy",
        "The stick is still being prepared. Please wait a moment, then try again.",
    )
}

/// What a locked screen may ask for. Every other route needs the console's
/// sign-in, so a new one is closed unless it is added here.
fn free_route(route: &str) -> bool {
    matches!(
        route,
        "state"
            | "unlock"
            | "password/setup"
            | "console/signin"
            | "console/lock"
            // The maintenance login's own password is asked on tty2.
            | "console/tty2"
            // The layout switch, where the password is typed (ADR 0059).
            | "keyboard/next"
            | "power/off"
            // The photo the person put behind Home and the lock screen
            // (ADR 0078), while the archive is open. Asked for by the clock,
            // so it must not count as use of the console either.
            | "home/background/photo"
            // A phone that is pairing (ADR 0017): its token is the credential.
            | "pair/v1/request"
            | "pair/v1/status"
    )
}

/// Server capabilities announced in the state (`features`).
const FEATURES: &[&str] = &[
    "connection_check",
    "setup_progress",
    "recovery_commit",
    "disks",
    "events",
    "log_save",
    "system_log",
    "disk_check",
    "disk_eject",
    "disk_rename",
    "status_levels",
    "prefs",
    "idle_lock_pref",
    "media_files",
    "archive_import",
    "archive_files",
    "archive_export",
    "pick_files",
    "archive_name",
    "archive_check",
    "colors",
    "home_photos",
    "clock",
    "gallery_session",
    "clock_sync",
    "clock_base",
    "clock_hand",
    "lock_hide",
    "home_hide",
    "update",
    "restore_ask",
    "network_settings",
    "password_change",
    "screen_brightness",
    "speed_test",
];

/// [`FEATURES`], plus `display_modes` when the image has `wlr-randr` and
/// `terminal` when the image carries it.
fn features() -> Vec<&'static str> {
    let mut f = FEATURES.to_vec();
    if display::modes_supported() {
        f.push("display_modes");
    }
    if std::path::Path::new("/usr/share/X11/xkb/rules/alp").exists() {
        f.push("keyboard_layouts");
    }
    if alp_live::scroll::supported() {
        f.push("natural_scrolling");
    }
    if alp_live::sound::supported() {
        f.push("sound");
    }
    if display::off_supported() {
        f.push("screen_off");
    }
    if live_terminal::available() {
        f.push("terminal");
    }
    if live_admin_shell::available() {
        f.push("admin_shell");
    }
    if live_user_shell::available() {
        f.push("user_shell");
    }
    if live_fileman::available() {
        f.push("file_manager");
    }
    if live_tunnel::available() {
        f.push("tunnel");
    }
    // People in photos (ADR 0052): only where the image carries alp-faces.
    if live_faces::available() {
        f.push("faces");
    }
    // Smart search (ADR 0056): only where the image carries alp-ml.
    if live_ml::available() {
        f.push("smart_search");
    }
    f
}

/// `GET log/system?start=0..4`: the text of this start's log (0) or an
/// earlier one's, for a signed-in console.
fn system_log(req: &Request) -> Result<Response, Fail> {
    let start = match live_media::query_param(&req.query, "start") {
        None => 0,
        Some(s) => s
            .parse::<u8>()
            .ok()
            .filter(|n| *n <= alp_live::live::EARLIER_STARTS)
            .ok_or_else(|| Fail::new("request.json", "\"start\" is not a start."))?,
    };
    let text = alp_live::live::system_log(start).map_err(|e| log_fail(&e))?;
    Ok(Response::json(200, &json!({"start": start, "text": text})))
}

fn log_fail(e: &str) -> Fail {
    match e {
        alp_live::live::NO_LOG => Fail::new("log.none", "There is no log of that start."),
        alp_live::live::NO_REPORT_DRIVE => Fail::new(
            "log.no_drive",
            "This disk has no report drive, so only the log of this start can be read.",
        ),
        e => {
            eprintln!("alpd: log: {e}");
            Fail::new(
                "log.read",
                "The report drive could not be used. Please try again.",
            )
        }
    }
}

fn not_open() -> Fail {
    Fail::new(
        "archive.not_open",
        "Set up the archive first; your photos are kept there.",
    )
}

/// Does `console/signin` open the index (as `unlock`)? Only while a password
/// was chosen and the index is not open yet ("locked"): the first password
/// after a restart. Never without a real index (unit tests, development).
fn signin_unlocks(require_index: bool, lock_state: &str, encrypting: bool) -> bool {
    require_index && lock_state == "locked" && !encrypting
}

/// The power job's last words before the computer goes (ADR 0053): the
/// same fact as the shutdown line's "opens-by-itself yes/no".
fn power_last_words(restart: bool, armed: bool, encrypted: bool) -> &'static str {
    match (restart, armed, encrypted) {
        (true, true, _) => "Restarting now… Your archive will open by itself after this restart.",
        (true, false, true) => {
            "Restarting now… Type your ALP-OS Password after the restart to open your archive."
        }
        (true, false, false) => "Restarting now…",
        (false, ..) => "Shutting down now…",
    }
}

/// After a restart, does the archive open by itself once (ADR 0053), or
/// ask for the password?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenAfter {
    Itself,
    Password,
}

/// The restart at the end of Start over never opens anything by itself
/// (crypto review 2026-12-22), whatever is left of the index.
const RESET_RESTART: OpenAfter = OpenAfter::Password;

/// Does this shutdown arm the one-time unlock? Only a restart that may
/// (`open`), on the installed system or the stick (`require_index`), not
/// after an install (`installing`: the next start is another disk).
fn restart_arms(restart: bool, open: OpenAfter, require_index: bool, installing: bool) -> bool {
    restart && open == OpenAfter::Itself && require_index && !installing
}

/// Does `req` come from root on this computer: does it carry alpd's root
/// token (`token`, see `reboot_schedule::ROOT_TOKEN`)? No token, no root.
fn root_call(req: &Request, token: Option<&str>) -> bool {
    match (req.header(reboot_schedule::ROOT_HEADER), token) {
        (Some(v), Some(t)) => !t.is_empty() && ct_eq(v.trim(), t),
        _ => false,
    }
}

/// After the index did not open on sign-in (`key`): sign in with a plain
/// password check after all? Not for a wrong password, a wait after wrong
/// ones, an encryption that runs or an opening that runs already: those
/// answers go to the person as they are. Any other failure (a damaged
/// index, a mount that failed) must not keep the owner out of the console.
fn signin_falls_back(key: &str) -> bool {
    !matches!(
        key,
        "password.wrong" | "password.wait" | "encrypt.running" | "index.busy"
    )
}

/// `pts` of a terminal start: the number of the screen's pty (ADR 0047).
fn pts_field(req: &Request) -> Result<u32, Fail> {
    crate::live_pty::pts_of(&*body(req)?).ok_or_else(|| {
        Fail::new(
            "request.json",
            "\"pts\" must be the number of the terminal window's pty.",
        )
    })
}

/// The archive's name in `field` of a request: `None` when
/// the request says nothing about it, `Some(None)` for `null` or an empty
/// text (no name).
fn new_name(b: &Value, field: &str) -> Result<Option<Option<String>>, Fail> {
    match b.get(field) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(Some(None)),
        Some(Value::String(s)) => name::clean(s)
            .map(|n| Some(Some(n)))
            .ok_or_else(name_refused),
        Some(_) => Err(name_refused()),
    }
}

fn name_refused() -> Fail {
    Fail::new(
        "archive.name",
        format!("Choose a name of 1 to {} characters.", name::MAX),
    )
}

/// The name typed in setup waits for the archive. Setup never fails over
/// it: the archive can be named later in Settings.
fn keep_new_name(b: &Value) {
    if let Ok(Some(n)) = new_name(b, "archive_name")
        && let Err(e) = name::choose(n.as_deref())
    {
        eprintln!("alpd: the archive's name was not kept: {e}");
    }
}

/// What a phone being paired calls this archive.
fn phone_name() -> String {
    archive::is_open()
        .then(name::of_open)
        .flatten()
        .map(|n| name::for_code(&n))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "ALPArchive".into())
}

/// The ids of the disks to change; none: only to look. Anything else than a
/// list of text is an error, never "only to look".
fn change_list(v: &Value) -> Result<Vec<String>, Fail> {
    let wrong = || Fail::new("request.json", "\"change\" must be a list of disks.");
    match v {
        Value::Null => Ok(Vec::new()),
        Value::Array(a) => a
            .iter()
            .map(|x| x.as_str().map(str::to_string).ok_or_else(wrong))
            .collect(),
        _ => Err(wrong()),
    }
}

fn password_field(req: &Request) -> Result<zeroize::Zeroizing<String>, Fail> {
    let b = body(req)?;
    Ok(zeroize::Zeroizing::new(
        field(&b, "password")?
            .as_str()
            .ok_or_else(|| Fail::new("request.json", "\"password\" must be text."))?
            .to_string(),
    ))
}

/// Value of cookie `name` in the request.
fn cookie<'a>(req: &'a Request, name: &str) -> Option<&'a str> {
    req.header("cookie")?.split(';').find_map(|c| {
        let (k, v) = c.trim().split_once('=')?;
        (k == name).then_some(v)
    })
}

/// Compare without stopping at the first difference.
fn ct_eq(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn random_hex() -> zeroize::Zeroizing<String> {
    use std::io::Read;
    let mut b = zeroize::Zeroizing::new([0u8; 32]);
    // /dev/urandom does not fail on Linux once booted. If it ever does, the
    // token is EMPTY (never the all-zero array, review M1): an empty token
    // never matches a cookie (ct_eq on length 0 vs. 64 hex characters).
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b[..]))
        .is_err()
    {
        return zeroize::Zeroizing::new(String::new());
    }
    zeroize::Zeroizing::new(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// A job that is about another disk than the archive's.
fn other_disk(job: &str) -> bool {
    matches!(job, "disk.check" | "disk.format" | "disk.rename")
}

/// What a job that ended by a bug says.
const FELL: &str = "the work stopped because of an error in ALP-OS";

/// Its code: the one the job's own failures have.
fn fell_code(id: &str) -> &'static str {
    match id {
        "archive.encrypt" => archive::CODE_ENCRYPT,
        "archive.reopen" => pool::CODE_REOPEN,
        "disk.check" => archive::CODE_TEST,
        "disk.prepare" => archive::CODE_PREPARE_DISK,
        "disk.format" => alp_live::format::CODE_FORMAT_FAILED,
        "reset" => archive::CODE_RESET,
        _ if disk_add::keeps_open(id) => diskadd::CODE,
        _ => archive::CODE_PREPARE,
    }
}

fn update_fell() -> Fail {
    Fail::new(
        "update.failed",
        "The update stopped because of an error. Please try again.",
    )
}

/// First character, then `•` (at most 8): names on the lock screen.
fn mask(s: &str) -> String {
    let mut it = s.chars();
    match it.next() {
        Some(c) => std::iter::once(c)
            .chain(std::iter::repeat_n('•', it.count().clamp(1, 8)))
            .collect(),
        None => String::new(),
    }
}

/// What the lock screen may show (contract: "Locked view").
/// One standing problem for `state.alerts` (T54).
fn alert(key: &str, level: &str, message: &str, code: Option<&str>) -> Value {
    json!({"key": key, "level": level, "message": message, "code": code})
}

/// The standing problems in a state (pure, T54): space, the archive's
/// error, Immich paused, the archive disk's own health. Each has a level
/// (ADR 0023); critical only from alpd's own checks (review R7).
/// "A", "A and B", "A, B and C".
/// Where the archive's unit is with opening the archive ([`opening_of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opening {
    /// Not opening: the state says why the archive is not open.
    No,
    /// Opening now (activating, or its start job queued).
    Running,
    /// The last try ran out of time ([`OPENING_LIMIT_SECS`], or systemd
    /// ended it at `TimeoutStartSec`): a disk that hangs, not "opening".
    TooLong,
}

/// How long a try may say "opening": the unit's `TimeoutStartSec` (3 min,
/// `alp-live-archive.service`).
const OPENING_LIMIT_SECS: u64 = 180;

const OPEN_TOO_LONG: &str = "The archive did not open within 3 minutes, so ALP-OS stopped trying. A disk may be failing or very slow. Restart the computer; if this happens again, check the disks.";

/// Tries after an opening that took too long.
#[derive(Default)]
struct Late {
    last: Option<Instant>,
    tries: u32,
}

impl Late {
    /// Once more? Three times at most, each given the unit's whole time.
    fn again(&mut self, now: Instant) -> bool {
        let wait = Duration::from_secs(OPENING_LIMIT_SECS + 90);
        if self.tries >= 3 || self.last.is_some_and(|t| now.duration_since(t) < wait) {
            return false;
        }
        self.last = Some(now);
        self.tries += 1;
        true
    }
}

/// Is the archive's unit opening the archive now? Asked only while the
/// index is open and the archive is not (the state's `missing` branch).
fn archive_opening() -> Opening {
    let out = |args: &[&str]| {
        Command::new("systemctl")
            .args(args)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    };
    let show = out(&[
        "show",
        "-p",
        "ActiveState,Result,InactiveExitTimestampMonotonic",
        ARCHIVE_UNIT,
    ]);
    // A start job still waiting (queued by the sign-in, not running yet).
    let jobs = out(&["list-jobs", "--no-legend", ARCHIVE_UNIT]);
    // Seconds since boot, as microseconds like systemd's monotonic stamps.
    // /proc/uptime counts a suspend too, so after one a try ends "opening"
    // early, never late.
    let now = std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|u| u.split_whitespace().next()?.parse::<f64>().ok())
        .map(|s| (s * 1e6) as u64);
    opening_of(&show, &jobs, now)
}

/// [`archive_opening`] from `systemctl show -p
/// ActiveState,Result,InactiveExitTimestampMonotonic`, `systemctl list-jobs
/// --no-legend` and the time since boot in microseconds (pure). Opening:
/// the unit is activating (for less than [`OPENING_LIMIT_SECS`]) or a
/// start job for it is queued. A try that ran longer, or that ended with
/// `Result=timeout`, is [`Opening::TooLong`]. A failed or inactive unit
/// without a job is not opening (then the state says why it is not open).
fn opening_of(show: &str, jobs: &str, now_us: Option<u64>) -> Opening {
    let field = |k: &str| {
        show.lines()
            .find_map(|l| l.strip_prefix(k)?.strip_prefix('='))
            .unwrap_or("")
            .trim()
    };
    let activating = field("ActiveState") == "activating";
    let queued = jobs.lines().any(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        f.get(1) == Some(&ARCHIVE_UNIT) && f.get(2) == Some(&"start")
    });
    if activating {
        let since = field("InactiveExitTimestampMonotonic")
            .parse::<u64>()
            .ok()
            .filter(|t| *t > 0);
        return match (since, now_us) {
            (Some(s), Some(n)) if n.saturating_sub(s) >= OPENING_LIMIT_SECS * 1_000_000 => {
                Opening::TooLong
            }
            _ => Opening::Running,
        };
    }
    if queued {
        Opening::Running
    } else if field("Result") == "timeout" {
        Opening::TooLong
    } else {
        Opening::No
    }
}

/// `archive.place` (pure): Live's folder archive names its partition; a
/// pool (whole disks prepared by ALP-OS, one or a two-disk copy) names
/// every member disk in its label, as the installer or setup showed them.
/// Owner report 0.2.93: a pool sent no place, so Home said "This computer"
/// and Settings a bare "Backup disk", read as the laptop's Windows disk.
fn place_json(place: Option<&archive::Part>, pool_names: &[String]) -> Value {
    match place {
        Some(p) => json!({"partuuid": p.partuuid, "name": p.name, "label": p.label}),
        None if !pool_names.is_empty() => {
            json!({"partuuid": null, "name": "", "label": list_names(pool_names)})
        }
        None => Value::Null,
    }
}

fn list_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// `lost`: the archive was restored without a disk that is lost for good.
/// When the disk that is left is not connected either, that comes first.
fn look_only_fail(missing: &[String], lost: bool) -> Option<Fail> {
    (lost && missing.is_empty()).then(|| {
        Fail::new(
            "archive.look_only",
            "A disk of this archive is lost. You can look at your files and copy them to another disk, but nothing new is saved here. When you have copied everything, choose Start over to set up a new archive.",
        )
        .with_code("ALP-STO-001")
    })
}

/// The archive is open, but every disk of it was unplugged. What was read a
/// moment ago may still open from memory, so the words do not wait for a
/// file that fails.
fn disk_away_fail(names: &[String], by_itself: bool) -> Fail {
    let (what, it) = match names {
        [] => (
            "The disk of your archive is not connected.".to_string(),
            "it",
        ),
        [one] => (
            format!("The disk of your archive is not connected: {one}."),
            "it",
        ),
        all => (
            format!(
                "The disks of your archive are not connected: {}.",
                list_names(all)
            ),
            "them",
        ),
    };
    let then = if by_itself {
        "again: the archive then opens by itself."
    } else {
        "again, then restart the computer."
    };
    Fail::new(
        "archive.disk_away",
        format!(
            "{what} Your photos cannot be opened and new photos are not saved. Connect {it} {then}"
        ),
    )
    .with_code("ALP-STO-001")
}

/// The open pool with disks not connected (ALP-STO-001): it is read-only
/// until they are back (alp_storage::pool::Opened::Degraded). A disk
/// connected again leaves the pool read-only until the next start
/// (`degraded`), so the alert stays, saying to restart.
///
/// A mirror whose disk dropped out while it was open goes on saving
/// (`saving`), without a second copy; it stays an alert, also with the disk
/// back, until the copy is repaired (`repair`, ADR 0067).
///
/// `broken`: a listed disk is connected, but could not be read when the
/// archive was opened (ADR 0072).
fn disk_missing_fail(
    missing: &[String],
    broken: bool,
    degraded: bool,
    saving: bool,
    repair: Option<Repair>,
) -> Option<Fail> {
    if missing.is_empty() {
        let (key, text) = match (degraded, repair) {
            (true, _) => (
                "archive.disk_missing",
                "A disk of your archive was missing when the computer started, so new photos are not saved. Every disk is connected now: restart the computer.",
            ),
            (false, None) => return None,
            (false, Some(Repair::Needed)) => (
                "archive.disk_repair",
                "A disk of your archive stopped working for a while and may miss some photos. New photos are still saved, but maybe without a second copy. Restart the computer with every disk connected: it then repairs the second copy.",
            ),
            (false, Some(Repair::Running)) => (
                "archive.disk_repair",
                "The second copy of your photos is being repaired, because a disk of your archive stopped working for a while. This can take hours. You can use everything meanwhile; keep every disk connected.",
            ),
            (false, Some(Repair::Failed)) => (
                "archive.disk_repair",
                "The second copy of your photos could not be repaired. New photos are still saved, but maybe without a second copy. Restart the computer to try again. If this message comes back, a disk may be failing: save the log for help.",
            ),
        };
        return Some(Fail::new(key, text).with_code("ALP-STO-001"));
    }
    let newest = if repair.is_some() {
        // Opened with the disk that had dropped out before.
        " The newest photos may be on that disk only."
    } else {
        ""
    };
    if broken && !saving {
        let (n, cable, end) = if missing.len() == 1 {
            ("A disk", "this disk's cable", "the disk is")
        } else {
            ("Disks", "these disks' cables", "the disks are")
        };
        return Some(
            Fail::new(
                "archive.disk_missing",
                format!(
                    "{n} of your archive cannot be read: {}. Your photos can still be viewed from the other disk, but new photos are not saved.{newest} Turn the computer off, check {cable}, then start it again. If this message comes back, {end} broken: copy your photos to another place soon.",
                    list_names(missing)
                ),
            )
            .with_code("ALP-STO-001"),
        );
    }
    let (n, it) = if missing.len() == 1 {
        ("A disk of your archive is missing", "it")
    } else {
        ("Disks of your archive are missing", "them")
    };
    let names = list_names(missing);
    let text = if saving {
        format!(
            "{n}: {names}. New photos are still saved, but without a second copy. Connect {it} again, then restart the computer: it then repairs the second copy."
        )
    } else {
        format!(
            "{n}: {names}. Your photos can still be viewed, but new photos are not saved until {it} {} back.{newest} Connect {it} again, then restart the computer.",
            if missing.len() == 1 { "is" } else { "are" },
        )
    };
    Some(Fail::new("archive.disk_missing", text).with_code("ALP-STO-001"))
}

fn alerts(st: &Value, archive_health: Option<&str>) -> Vec<Value> {
    let mut v = Vec::new();
    let space = |what: &str, word: &Value, v: &mut Vec<Value>| match word.as_str() {
        Some("low") => v.push(alert(
            &format!("{what}.space_low"),
            "action",
            if what == "index" {
                "The ALP-OS USB stick is almost full."
            } else {
                "The backup disk is almost full."
            },
            Some("ALP-STO-003"),
        )),
        Some("full") => v.push(alert(
            &format!("{what}.space_full"),
            "now",
            if what == "index" {
                "The ALP-OS USB stick is full. New photos are not saved."
            } else {
                "The backup disk is full. New photos are not saved."
            },
            Some("ALP-STO-003"),
        )),
        _ => {}
    };
    space("index", &st["index"]["space"], &mut v);
    space("archive", &st["archive"]["space"], &mut v);
    for at in [&st["archive"]["error"], &st["immich"]["error"]] {
        if let (Some(key), Some(level), Some(msg)) = (
            at["key"].as_str(),
            at["level"].as_str(),
            at["message"].as_str(),
        ) {
            v.push(alert(key, level, msg, at["code"].as_str()));
        }
    }
    if st["hardware"]["root_elsewhere"] == true {
        v.push(alert(
            "system.start_stick_in",
            "action",
            "The computer started from the ALP-OS USB stick. Shut down the computer, take out the stick, then turn the computer on again.",
            Some("ALP-BOOT-002"),
        ));
    }
    if st["system"]["too_hot"] == true {
        v.push(alert(
            "system.too_hot",
            "now",
            "This computer is too hot. Turn it off and let it cool down, and keep its air openings free. If it happens again, have the fan cleaned.",
            Some("ALP-HW-110"),
        ));
    }
    v.extend(disk_add::alert_of(&st["archive"]["adding"]));
    if st["archive"]["check"]["lost"]
        .as_u64()
        .is_some_and(|n| n > 0)
    {
        v.push(alert(
            "archive.damaged",
            "now",
            // Without a second copy the check finds damage, never repairs
            // it; with one, both copies are bad.
            if st["archive"]["safety"]["repairs"] == false {
                "Some saved files are damaged and cannot be repaired here, because each file is kept once. Keep the originals on your phone or computer and copy the damaged ones again. An archive on two disks repairs damage from the second copy."
            } else {
                "Some saved files are damaged. Keep the originals on your phone or computer and copy the damaged ones again."
            },
            Some(poolcheck::CODE),
        ));
    }
    match archive_health {
        Some("failing") => v.push(alert(
            "archive.disk_failing",
            "critical",
            "The backup disk says it may fail soon. Stop using the archive and copy your photos to a new disk now.",
            Some(archive::CODE_SMART),
        )),
        Some("wear") => v.push(alert(
            "archive.disk_wear",
            "action",
            "The backup disk is wearing out. Plan to move your photos to a new disk soon.",
            Some("ALP-STO-002"),
        )),
        _ => {}
    }
    v
}

/// `state.status`: the most serious alert, or `{"level": "ok"}`.
fn status_of(alerts: &[Value]) -> Value {
    let rank = |a: &Value| {
        alp_live::fail::LEVELS
            .iter()
            .position(|l| a["level"] == *l)
            .unwrap_or(0)
    };
    alerts
        .iter()
        .max_by_key(|a| rank(a))
        .cloned()
        .unwrap_or_else(|| json!({"level": "ok", "key": null, "message": null, "code": null}))
}

/// What a locked console gets. Names are always shortened; what the
/// person chose to hide on the lock screen (`prefs.lock_hide`) is not sent
/// at all, and `console.hidden` says which items those are so the screen
/// can say so.
/// `setup.place`, the first setup step on the start stick (owner decision
/// 2026-11-25): where ALP-OS lives is chosen before anything else.
/// - `choose`: running from a USB stick with nothing set up: show the
///   install choice (install on a disk, or keep running from the stick).
/// - `installed`: installed on a disk from this stick: remove the stick
///   and restart; setup goes on there.
/// - `done`: the place is settled (an installed disk, or the stick kept:
///   its archive disks chosen, or a password set on it; owner 2026-11-29:
///   keeping the stick needs no disk first, the archive's place comes
///   after the password).
fn setup_place(st: &Value) -> &'static str {
    let job = &st["install"]["job"];
    if job["result"] == "ok" && job["running"] == false {
        // Setup v3 (ADR 0034): the archive on the installed disks is
        // prepared next, still from the stick; "Restart" once it is closed.
        // Settings > Advanced (a password on the stick) has no such step.
        return if st["pool"] != "none" {
            "done"
        } else if st["install"]["target"]["state"] == "done" || st["lock"]["state"] != "setup" {
            "installed"
        } else {
            "preparing"
        };
    }
    if st["pool"] != "none" || st["install"]["available"] != true {
        return "done";
    }
    if st["hardware"]["on_stick"] != true {
        return "done";
    }
    // Setup v3: the installer runs from the setup's loading page.
    if job["running"] == true && st["lock"]["state"] == "setup" {
        return "preparing";
    }
    // A password on the stick (the index is open or locked): it was kept
    // (installing comes before the password; later only from Settings >
    // Advanced). Any other lock state still asks.
    if matches!(st["lock"]["state"].as_str(), Some("open" | "locked")) {
        "done"
    } else {
        "choose"
    }
}

/// Are the open archive's files encrypted (ADR 0029 decision 4)? The
/// installed pool's record says so; Live's archive record by its format
/// (the plain folder is not; the gocryptfs folder and the old LUKS file
/// are); only without either does the protection level decide.
fn archive_encrypted(
    pool: Option<bool>,
    live: Option<archive::Format>,
    plain_level: impl FnOnce() -> bool,
) -> bool {
    match (pool, live) {
        (Some(enc), _) => enc,
        (None, Some(f)) => f != archive::Format::Plain,
        (None, None) => !plain_level(),
    }
}

/// `create-pool` before the hardware check is done: whether ALP-OS runs
/// from the stick is never guessed. Owner 2026-12-12 (real-computer test of
/// 0.2.89): a whole disk may be used without encryption on the stick too
/// (it was refused before, ADR 0029 decision 2, and the screen then chose
/// encryption by itself). Encryption is only ever the person's choice.
fn create_pool_refusal(
    on_stick: Option<bool>,
    encrypted: bool,
    plain_reopen: bool,
) -> Option<Fail> {
    if encrypted || plain_reopen || on_stick.is_some() {
        return None;
    }
    Some(Fail::new(
        "archive.not_ready",
        "ALP-OS is still checking this computer. Try again in a moment.",
    ))
}

/// The hottest temperature sensor, in whole degrees Celsius; `None`
/// without sensors.
fn temperature_c(sys: &Path) -> Option<i64> {
    sensors(sys).into_iter().map(|s| s.c).max()
}

/// One temperature sensor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Sensor {
    /// Whole degrees Celsius.
    pub c: i64,
    /// The limit its maker gave it (hwmon `temp*_crit`).
    pub limit: Option<i64>,
    /// The part by its driver's name ("coretemp", "nvme"), and which of its
    /// sensors this is ("temp1", "Tctl").
    pub part: String,
    pub label: String,
}

/// Every temperature sensor (hwmon and thermal zones report millidegrees),
/// Readings outside 1..=150 °C are sensor noise and ignored.
pub(crate) fn sensors(sys: &Path) -> Vec<Sensor> {
    let word = |f: &Path| {
        std::fs::read_to_string(f)
            .map(|t| t.trim().to_string())
            .unwrap_or_default()
    };
    let degrees = |f: &Path| {
        let m: i64 = std::fs::read_to_string(f).ok()?.trim().parse().ok()?;
        Some((m + 500).div_euclid(1000))
    };
    let mut out = Vec::new();
    for (dir, prefix) in [("class/hwmon", "hwmon"), ("class/thermal", "thermal_zone")] {
        let Ok(rd) = std::fs::read_dir(sys.join(dir)) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.starts_with(prefix) {
                continue;
            }
            if prefix == "thermal_zone" {
                out.extend(degrees(&e.path().join("temp")).map(|c| Sensor {
                    c,
                    limit: None,
                    part: word(&e.path().join("type")),
                    label: String::new(),
                }));
                continue;
            }
            let part = word(&e.path().join("name"));
            for f in std::fs::read_dir(e.path()).into_iter().flatten().flatten() {
                let n = f.file_name().to_string_lossy().into_owned();
                if let Some(sensor) = n.strip_suffix("_input").filter(|n| n.starts_with("temp"))
                    && let Some(c) = degrees(&f.path())
                {
                    let label = word(&e.path().join(format!("{sensor}_label")));
                    out.push(Sensor {
                        c,
                        limit: degrees(&e.path().join(format!("{sensor}_crit"))),
                        part: part.clone(),
                        label: if label.is_empty() {
                            sensor.into()
                        } else {
                            label
                        },
                    });
                }
            }
        }
    }
    out.retain(|s| (1..=150).contains(&s.c));
    out
}

/// One phone, one row (ADR 0033 §17, owner decision 2026-12-14): each
/// photo-service sign-in that nginx tagged with a listed paired phone's
/// certificate serial joins that phone. A pairing gets `connected` (it has a
/// sign-in), `last_seen` and `app_version`; a sign-in gets `pairing` (the
/// serial, or null when it belongs to no listed phone: the Immich app in
/// compatibility mode, or a phone signed in before the tag). A phone counts
/// as paired only when it is fully connected: a pairing and a sign-in.
fn link_phones(pairing: &mut Value, phone: &mut Value) {
    let live: Vec<String> = pairing["devices"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|d| !d["revoked"].as_bool().unwrap_or(false))
        .filter_map(|d| d["serial"].as_str().map(str::to_string))
        .collect();
    let mut unlinked = 0u64;
    // `get_mut`, not `[]`: indexing a null value would turn it into an object.
    if let Some(devs) = phone.get_mut("devices").and_then(Value::as_array_mut) {
        for d in devs {
            if !d["pairing"]
                .as_str()
                .is_some_and(|p| live.iter().any(|l| l == p))
            {
                d["pairing"] = Value::Null;
                unlinked += 1;
            }
        }
    }
    let sessions = phone
        .get("devices")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut connected = 0u64;
    if let Some(devs) = pairing.get_mut("devices").and_then(Value::as_array_mut) {
        for p in devs {
            // Sessions are sorted most recently seen first.
            let mine = sessions
                .iter()
                .find(|d| d["pairing"].is_string() && d["pairing"] == p["serial"]);
            p["connected"] = mine.is_some().into();
            p["last_seen"] = mine.map_or(Value::Null, |d| d["last_seen"].clone());
            p["app_version"] = mine.map_or(Value::Null, |d| d["app_version"].clone());
            if mine.is_some() && !p["revoked"].as_bool().unwrap_or(false) {
                connected += 1;
            }
        }
    }
    if phone.is_object() {
        phone["paired"] = (connected > 0).into();
        phone["phones"] = (connected + unlinked).into();
    }
}

/// The archive's disks by their first letter only, in its own words too.
fn mask_disks(archive: &mut Value) {
    let mut said = Vec::new();
    for k in ["disks", "missing_disks"] {
        let list = archive.get_mut(k).and_then(Value::as_array_mut);
        for d in list.into_iter().flatten() {
            if let Some(s) = d.as_str().map(mask) {
                said.push((d.as_str().unwrap_or_default().to_string(), s.clone()));
                *d = s.into();
            }
        }
    }
    if archive["adding"].is_object() {
        for k in ["disk", "first", "replaces"] {
            if let Some(s) = archive["adding"][k].as_str().map(mask) {
                archive["adding"][k] = s.into();
            }
        }
    }
    // Nobody replaces a disk while the screen is locked.
    for k in ["replaces", "replaces_part"] {
        if archive[k].is_string() {
            archive[k] = Value::Null;
        }
    }
    if let Some(m) = archive["error"]["message"].as_str() {
        let mut m = m.to_string();
        for (name, short) in said.iter().filter(|(n, _)| !n.is_empty()) {
            m = m.replace(name, short);
        }
        archive["error"]["message"] = m.into();
    }
}

fn locked_view(v: &mut Value, hide: &[&str]) {
    v["console"]["state"] = "locked".into();
    v["console"]["hidden"] = json!(hide);
    let hidden = |k: &str| hide.contains(&k);
    // The number of connected phones always shows (owner 2026-11-25);
    // hiding "phones" hides their names only.
    if hidden("phones") {
        v["phone"]["devices"] = json!([]);
    }
    if hidden("network")
        && let Some(ports) = v["network"]["ports"].as_array_mut()
    {
        for p in ports {
            p["ssid"] = Value::Null;
        }
    }
    if hidden("space") {
        for part in ["archive", "index"] {
            for k in ["free_bytes", "size_bytes"] {
                if !v[part][k].is_null() {
                    v[part][k] = Value::Null;
                }
            }
        }
    }
    if hidden("backup") {
        v["phone"]["photos"] = json!(0);
        v["phone"]["last_upload"] = Value::Null;
    }
    v["hardware"]["report_file"] = Value::Null;
    // What the family calls it: their own surname, often.
    v["archive"]["name"] = Value::Null;
    if let Some(place) = v["archive"]["place"].as_object_mut() {
        for k in ["name", "label"] {
            if let Some(s) = place.get(k).and_then(Value::as_str).map(mask) {
                place.insert(k.into(), s.into());
            }
        }
    }
    v["archive"]["devices"] = json!([]);
    mask_disks(&mut v["archive"]);
    if let Some(ports) = v["network"]["ports"].as_array_mut() {
        for p in ports {
            if let Some(s) = p["ssid"].as_str().map(mask) {
                p["ssid"] = s.into();
            }
        }
    }
    v["phone"]["server_url"] = Value::Null;
    v["phone"]["account"] = Value::Null;
    v["phone"]["connected_now"] = json!([]);
    v["pairing"]["pending"] = json!([]);
    v["pairing"]["devices"] = json!([]);
    // Remote access: whether it is on and its status, nothing else.
    v["tunnel"] = json!({"on": v["tunnel"]["on"], "status": v["tunnel"]["status"]});
    if let Some(devs) = v["phone"]["devices"].as_array_mut() {
        for d in devs {
            for k in ["id", "app_version", "pairing"] {
                d[k] = Value::Null;
            }
            if let Some(s) = d["name"].as_str().map(mask) {
                d["name"] = s.into();
            }
        }
    }
    v["chain"]["chain_id"] = Value::Null;
    // Only what the lock page's banner shows: no disks, models or sizes.
    if let Some(events) = v["events"].as_array_mut() {
        events.retain(|e| {
            matches!(
                e["kind"].as_str(),
                Some("recovery.replace" | "password.change" | "encryption.on" | "admin_shell")
            )
        });
        for e in events {
            *e = json!({"at": e["at"], "kind": e["kind"], "result": e["result"]});
        }
    }
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The three-word check is mandatory (owner decision 2026-12-13, 0.3):
/// a words commit that asks to skip it (`"skip_check": true`, sent by
/// 0.2.89 clients) is refused, so no code is kept that was never typed
/// back.
fn refuse_skip_check(b: &Value) -> Result<(), Fail> {
    if b.get("skip_check").and_then(Value::as_bool) == Some(true) {
        return Err(Fail::new(
            "recovery.check_required",
            "Please type the three words asked for. This check makes sure your paper is right.",
        ));
    }
    Ok(())
}

/// `GET phone/connection`: addresses, the certificate file, what nginx
/// really sends on each address, the pairing mode and nginx's last refused
/// requests (it logs only 4xx/5xx, paths without query strings: no secrets).
/// Read by nginx's unit (journald's own field), not by the syslog tag that
/// any local process could forge (security review N1); the lines are shown
/// as plain text only.
fn connection_check() -> Value {
    let ports = live::ports();
    let addrs = live::addresses(&ports);
    let mut v = alp_live::tls::check(&addrs);
    v["addresses"] = json!(addrs);
    v["ports"] = json!(ports
        .iter()
        .map(|p| json!({"name": p.name, "wifi": p.wifi, "carrier": p.carrier, "address": p.address}))
        .collect::<Vec<_>>());
    v["index_open"] = json!(index::is_open());
    v["only_paired_phones"] = json!(index::is_open() && pairing::strict());
    let refused = Command::new("journalctl")
        .args([
            "-b",
            "_SYSTEMD_UNIT=nginx.service",
            "--no-pager",
            "-o",
            "short-iso",
            "-n",
            "20",
        ])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    v["refused_requests"] = json!(refused);
    v["clock"] = clock_json();
    v
}

/// `state.clock` (feature `clock`): the computer's time in seconds since
/// 1970 (UTC), whether it was set from the network and when
/// (`synced_at`, feature `clock_sync`), and what the person said about the
/// hardware clock since this start (`base`: "local", "utc" or null;
/// feature `clock_base`); `by_hand`: the person set the time. A clock that was not set from the network can
/// be hours off (a hardware clock kept in local time is read as UTC): the
/// 0.2.5-test1 field report.
fn clock_json() -> Value {
    json!({
        "now": clock::now(),
        "synced": clock::synced(),
        "synced_at": clock::synced_at(),
        "base": clock::base().map(|local| if local { "local" } else { "utc" }),
        "by_hand": clock::by_hand(),
    })
}

/// Does `secret` open the encrypted old archive on `disk`, and which
/// disks is it on? Read only; the disks are looked for only once it opens.
fn old_disks(disk: &str, secret: pool::OldSecret) -> Result<Option<pool::WholeOld>, String> {
    if pool::test_old(disk, secret)? {
        pool::whole_old(disk, Some(secret))
    } else {
        Ok(None)
    }
}

fn whole_json(w: &pool::WholeOld) -> Response {
    Response::json(
        200,
        &json!({"opens": true, "disks": w.disks, "missing": w.missing}),
    )
}

fn old_failed(e: String) -> Fail {
    let key = match e.as_str() {
        pool::NO_PASSWORD_SLOT => "restore.no_password_slot",
        pool::OLD_COPIES => "restore.copies",
        pool::LEFT_IT => "restore.left_it",
        _ => "archive.failed",
    };
    Fail::new(key, e)
}

/// Opens the old pool for the `archive.reopen` job, with its progress.
type ReopenFn = Box<dyn FnOnce(&mut dyn FnMut(&str)) -> Result<(), String> + Send>;

/// After the words opened an old archive: the disks' password slots get
/// the ALP-OS Password this system was set up with (ADR 0041). The archive
/// is open by now; a failure is only logged (the archive works, and the
/// next sign-in tries again), never with the password.
fn sync_after_reopen(pw: &str) {
    pool::password_changed();
    if let Err(e) = pool::password_sync(pw, true) {
        eprintln!("alpd: password key on the restored archive disks not set yet: {e}");
    }
}

#[cfg(test)]
mod rating_tests {
    use super::*;

    #[test]
    fn the_images_wait_for_the_archive_after_setups_password() {
        let s = Duration::from_secs;
        // The old archive is being opened, however long it takes.
        assert!(!unpack_now(false, true, s(1000)));
        assert!(!unpack_now(true, true, s(5)));
        // Open; or nobody opens one ("Later").
        assert!(unpack_now(true, false, s(5)));
        assert!(!unpack_now(false, false, s(5)));
        assert!(unpack_now(false, false, UNPACK_WAIT));
    }

    #[test]
    fn the_rating_goes_out_as_keys() {
        let v = rating_json(&alp_hw::rating::Rating::from_score(1));
        assert_eq!(v["score"], 1);
        assert_eq!(v["label"], "rating.not_recommended");
        assert_eq!(v["search"], "rating.search.none");
        assert_eq!(v["not_recommended"], true);
        let v = rating_json(&alp_hw::rating::Rating::from_score(9));
        assert_eq!(v["label"], "rating.perfect");
        assert_eq!(v["not_recommended"], false);
    }
}

#[cfg(test)]
mod tests {
    /// Audit K009-02: a question systemd did not answer is not an ended unit.
    #[test]
    fn only_a_clear_answer_ends_a_unit() {
        assert!(ended(Some(3)) && ended(Some(4)));
        for unclear in [None, Some(0), Some(1)] {
            assert!(!ended(unclear), "{unclear:?}");
        }
        assert_eq!(bounded_code("sleep", &["5"], 0), None);
        assert_eq!(bounded_code("sh", &["-c", "exit 3"], 5), Some(3));
    }

    #[test]
    fn stop_is_offered_only_where_it_stops_something() {
        let mut j = Job::start("archive.create", "preparing", "", Some(0));
        assert_eq!(j.json()["can_cancel"], true);
        j.whole = true;
        assert_eq!(j.json()["can_cancel"], false);
    }

    #[test]
    fn a_lock_is_waited_for_but_not_for_ever() {
        let m = Mutex::new(());
        let held = lock(&m);
        assert!(lock_within(&m, Duration::from_millis(250)).is_none());
        drop(held);
        assert!(lock_within(&m, Duration::ZERO).is_some());
    }

    /// "Restart gallery" pressed while a slow look at the gallery is under
    /// way: that look is old and does not bring "didn't start" back.
    #[test]
    fn an_opening_that_took_too_long_is_tried_three_times() {
        let (mut late, t) = (Late::default(), Instant::now());
        let at = |s: u64| t + Duration::from_secs(s);
        assert!(late.again(at(0)));
        assert!(!late.again(at(2)));
        assert!(late.again(at(300)) && late.again(at(600)));
        assert!(!late.again(at(9000)));
    }

    #[test]
    fn an_older_look_does_not_undo_a_restart() {
        let mut now = ImmichCache {
            starting_since: Some(Instant::now()),
            at: Some(Instant::now()),
            state: json!({"stuck": true}),
            ..ImmichCache::default()
        };
        let slow = now.clone();
        now.starting_since = None;
        now.look_again();
        now.answered(slow);
        assert!(now.starting_since.is_none() && now.at.is_none());
        let mut next = now.clone();
        next.at = Some(Instant::now());
        next.state = json!({"stuck": false});
        now.answered(next);
        assert!(now.at.is_some());
        assert_eq!(now.state["stuck"], false);
    }

    #[test]
    fn an_unpack_without_progress_goes_idle() {
        let t0 = std::time::Instant::now();
        let mut prev = None;
        use std::time::Duration;
        assert_eq!(super::load_idle_for(&mut prev, (1, 10), t0), Duration::ZERO);
        let later = t0 + Duration::from_secs(900);
        assert_eq!(
            super::load_idle_for(&mut prev, (1, 10), later),
            Duration::from_secs(900)
        );
        // Progress resets the clock.
        assert_eq!(
            super::load_idle_for(&mut prev, (1, 20), later),
            Duration::ZERO
        );
    }

    use super::*;

    /// A [`live`] with some of its parts replaced, for the tests of the
    /// modules beside this file.
    pub(super) fn live_with(name: &str, change: impl FnOnce(&mut Live)) -> Arc<Live> {
        let mut l = Arc::try_unwrap(live(name)).ok().unwrap();
        change(&mut l);
        Arc::new(l)
    }

    fn live(name: &str) -> Arc<Live> {
        let d = std::env::temp_dir().join(format!("alpd-chain-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let l = Live::new(chain::Store::new(d));
        assert_eq!(l.need_open().unwrap_err().key, "locked");
        Arc::new(Live {
            require_index: false,
            password_ok: |pw| {
                if pw == "right password" {
                    Ok(())
                } else {
                    Err(Fail::new("password.wrong", "That is not the password."))
                }
            },
            wipe: |_, _, _| panic!("wipe must not run in this test"),
            format: |_, _| panic!("format must not run in this test"),
            serious: || false,
            prefs: Arc::new(Mutex::new(prefs::Prefs::default())),
            prefs_file: std::env::temp_dir()
                .join(format!("alpd-prefs-{name}-{}.json", std::process::id())),
            randr: fake_randr,
            clock_set: fake_clock_set,
            clock_hand: fake_clock_hand,
            revert_after: Duration::from_millis(300),
            net: network::Net::for_test(name, network::test_ports),
            keyboard: keyboard::Keyboard::for_test(name),
            speakers: speakers::Speakers::new(),
            ..Arc::try_unwrap(l).ok().unwrap()
        })
    }

    /// What `clock/base` asked for (the test machine's clock is not moved).
    static CLOCK_CALLS: Mutex<Vec<Option<String>>> = Mutex::new(Vec::new());

    fn fake_clock_set(zone: Option<&str>) -> Result<(), String> {
        lock(&CLOCK_CALLS).push(zone.map(str::to_string));
        Ok(())
    }

    /// A hardware clock that reads 1000 seconds after 2027 began.
    fn fake_clock_hand(at: Option<u64>, sure: bool) -> Result<Option<i64>, clock::NotSet> {
        match at {
            Some(0) => Err(String::from("this time cannot be").into()),
            Some(t) if t > 1_800_000_000 && !sure => Err(clock::NotSet::Far),
            at => Ok(at.map(|t| t as i64 - 1_798_762_600)),
        }
    }

    /// The `wlr-randr` calls the display tests made (no screen here).
    static RANDR_CALLS: Mutex<Vec<Vec<String>>> = Mutex::new(Vec::new());

    fn fake_randr(args: &[String]) -> Result<String, String> {
        lock(&RANDR_CALLS).push(args.to_vec());
        Ok("eDP-1 \"Screen\"\n  Enabled: yes\n  Modes:\n    1920x1080 px, 60.000000 Hz (preferred, current)\n    1280x720 px, 60.000000 Hz\n"
            .into())
    }

    #[test]
    fn a_pairing_and_its_sign_in_are_one_phone() {
        let mut pairing = json!({"devices": [
            {"serial": "AA01", "name": "Dana", "model": "Pixel 8", "revoked": false},
            {"serial": "BB02", "name": "Old", "model": "Pixel 6", "revoked": false},
        ]});
        let mut phone = json!({"paired": true, "phones": 4, "devices": [
            {"id": "s1", "name": "Pixel 8", "last_seen": "2026-12-14T10:00:00.000Z", "app_version": "3.3.3", "pairing": "AA01"},
            {"id": "s2", "name": "Pixel 8", "last_seen": "2026-12-13T10:00:00.000Z", "app_version": "3.3.3", "pairing": "AA01"},
            {"id": "s3", "name": "Galaxy", "last_seen": "2026-12-12T10:00:00.000Z", "app_version": "3.3.3", "pairing": null},
            {"id": "s4", "name": "Gone", "last_seen": "2026-12-11T10:00:00.000Z", "app_version": "3.3.3", "pairing": "CC03"},
        ]});
        link_phones(&mut pairing, &mut phone);
        let p = &pairing["devices"];
        assert_eq!(p[0]["connected"], true);
        assert_eq!(p[0]["last_seen"], "2026-12-14T10:00:00.000Z");
        // Paired but never signed in: not fully connected.
        assert_eq!(p[1]["connected"], false);
        assert!(p[1]["last_seen"].is_null());
        // A tag of a phone no longer listed counts as not paired.
        assert!(phone["devices"][3]["pairing"].is_null());
        assert_eq!(phone["devices"][0]["pairing"], "AA01");
        assert_eq!(phone["paired"], true);
        // Dana's phone (two sign-ins, one row) and two sign-ins without a pairing.
        assert_eq!(phone["phones"], 3);
    }

    #[test]
    fn sign_ins_alone_do_not_make_a_phone_paired() {
        let mut pairing = json!({"devices": [
            {"serial": "AA01", "name": "Dana", "model": "Pixel 8", "revoked": false},
        ]});
        let mut phone = json!({"devices": [
            {"id": "s3", "name": "Galaxy", "last_seen": "2026-12-12T10:00:00.000Z", "pairing": null},
        ]});
        link_phones(&mut pairing, &mut phone);
        assert_eq!(phone["paired"], false);
        assert_eq!(phone["phones"], 1);
        let mut phone = Value::Null;
        link_phones(&mut pairing, &mut phone);
        assert!(phone.is_null());
        let mut none = Value::Null;
        link_phones(&mut none, &mut phone);
        assert!(none.is_null());
    }

    #[test]
    fn the_setup_does_not_end_without_the_recovery_words() {
        let a = |state: &str, encrypted: Value, recovery: &str, error: Value| {
            words_owed(&json!({"state": state, "encrypted": encrypted,
                "recovery": recovery, "error": error}))
        };
        assert!(a("open", json!(true), "none", Value::Null));
        assert!(!a("open", json!(true), "set", Value::Null));
        assert!(!a("open", json!(false), "none", Value::Null));
        assert!(!a("none", Value::Null, "none", Value::Null), "skipped");
        let look = json!({"key": "archive.look_only"});
        assert!(!a("open", json!(true), "none", look));
    }

    /// "Back" after an old archive did not open is for the stick alone, and
    /// only while that archive waits.
    #[test]
    fn the_old_archive_is_let_go_of_only_where_one_waits() {
        let l = live("reopen-cancel");
        let cancel = || key_of(&call(&l, "POST", "archive/reopen-pool/cancel", "{}"));
        lock(&l.hardware)["on_stick"] = false.into();
        assert_eq!(cancel(), "archive.no_pool_plan");
        lock(&l.hardware)["on_stick"] = true.into();
        assert_eq!(cancel(), "archive.not_closed", "no seed on this machine");
        *lock(&l.archive_job) = Some(Job::start("archive.reopen", "x", "x", None));
        assert_eq!(cancel(), "archive.busy");
        assert!(!free_route("archive/reopen-pool/cancel"));
    }

    fn key_of(v: &(u16, Value)) -> String {
        key(v).1.unwrap_or_default().to_string()
    }

    #[test]
    fn setup_progress_takes_known_steps_only() {
        let ok = |v: Value| setup_request(&v).ok();
        assert_eq!(ok(json!({})), Some((None, false)));
        assert_eq!(ok(json!({"complete": true})), Some((None, true)));
        // Kept once each, in the order of the steps.
        assert_eq!(
            ok(json!({"skipped": ["phone", "network", "phone"]})),
            Some((Some(vec!["network", "phone"]), false))
        );
        assert_eq!(ok(json!({"skipped": []})), Some((Some(vec![]), false)));
        for bad in [
            json!({"skipped": ["network", "nonsense"]}),
            json!({"skipped": ["../x"]}),
            json!({"skipped": [1]}),
            json!({"skipped": "network"}),
            json!({"complete": false}),
            json!({"complete": 1}),
            json!({"other": true}),
        ] {
            let e = setup_request(&bad)
                .err()
                .unwrap_or_else(|| panic!("{bad} was taken"));
            assert_eq!(e.key, "setup.invalid");
        }
    }
    /// Owner report 0.2.93: right after the sign-in the archive is being
    /// opened; the screen showed a warning instead of "opening".
    #[test]
    fn the_archive_is_opening_while_its_unit_starts() {
        let show = |state: &str, result: &str, since: u64| {
            format!(
                "ActiveState={state}\nResult={result}\nInactiveExitTimestampMonotonic={since}\n"
            )
        };
        let s = 1_000_000;
        let now = Some(1000 * s);
        let started = show("activating", "success", 990 * s);
        assert_eq!(opening_of(&started, "", now), Opening::Running);
        let queued = "412 alp-live-archive.service start waiting\n";
        assert_eq!(
            opening_of(&show("inactive", "success", 0), queued, now),
            Opening::Running
        );
        // No clock or no stamp: still opening (systemd ends it at 3 min).
        assert_eq!(opening_of(&started, "", None), Opening::Running);
        // Review S1: a disk that hangs the try is no longer "opening"
        // after 3 minutes, and a try systemd ended at its limit is an error.
        let long = show("activating", "success", 1000 * s - OPENING_LIMIT_SECS * s);
        assert_eq!(opening_of(&long, "", now), Opening::TooLong);
        assert_eq!(
            opening_of(&show("failed", "timeout", 10 * s), "", now),
            Opening::TooLong
        );
        // A new try after a timed-out one is opening again.
        assert_eq!(
            opening_of(&show("failed", "timeout", 10 * s), queued, now),
            Opening::Running
        );
        // Failed otherwise, or never started: the state says why.
        assert_eq!(
            opening_of(&show("failed", "exit-code", 10 * s), "", now),
            Opening::No
        );
        assert_eq!(opening_of("", "", now), Opening::No);
        // Being stopped (Start over, shutdown) is not opening.
        assert_eq!(
            opening_of(
                &show("deactivating", "success", 10 * s),
                "9 alp-live-archive.service stop running\n",
                now
            ),
            Opening::No
        );
        // Another unit's start job is not this one's.
        assert_eq!(
            opening_of(
                &show("inactive", "success", 0),
                "9 alp-immich.service start waiting\n",
                now
            ),
            Opening::No
        );
    }

    /// Owner report 0.2.93: a two-disk copy (pool) named no disk, so the
    /// screen fell back to "This computer" (read as the Windows disk).
    #[test]
    fn the_archive_place_names_every_pool_disk() {
        let names = [
            "WDC WD5000LPCX (500 GB)".to_string(),
            "SanDisk 3.2Gen1 (31 GB)".into(),
        ];
        let v = place_json(None, &names);
        assert_eq!(
            v["label"],
            "WDC WD5000LPCX (500 GB) and SanDisk 3.2Gen1 (31 GB)"
        );
        assert!(v["partuuid"].is_null());
        assert_eq!(
            place_json(None, &names[..1])["label"],
            "WDC WD5000LPCX (500 GB)"
        );
        // No pool and no folder archive: no place.
        assert!(place_json(None, &[]).is_null());
        // Live's folder archive keeps its partition.
        let p = archive::Part {
            name: "sdb1".into(),
            partuuid: "a1".into(),
            label: "Photos".into(),
            ..Default::default()
        };
        let v = place_json(Some(&p), &names);
        assert_eq!(
            (v["name"].as_str(), v["label"].as_str()),
            (Some("sdb1"), Some("Photos"))
        );
    }

    #[test]
    fn lock_screen_hides_names() {
        let mut v = json!({"console": {"state": "open"}, "hardware": {"report_file": "hw.txt"},
            "archive": {"place": {"name": "sdb1", "label": "My Passport"},
                        "disks": ["WDC Blue (500 GB)", "SanDisk (31 GB)"], "name": "Family"},
            "network": {"ports": [{"ssid": "Home"}, {"ssid": null}]},
            "phone": {"server_url": "https://x", "account": "family@x", "photos": 3},
            "chain": {"chain_id": "ab"}});
        locked_view(&mut v, &[]);
        assert_eq!(v["console"]["state"], "locked");
        assert_eq!(v["archive"]["place"]["label"], "M••••••••");
        assert_eq!(v["archive"]["place"]["name"], "s•••");
        assert!(v["archive"]["name"].is_null());
        assert_eq!(v["archive"]["disks"], json!(["W••••••••", "S••••••••"]));
        assert_eq!(v["network"]["ports"][0]["ssid"], "H•••");
        assert!(v["network"]["ports"][1]["ssid"].is_null());
        assert!(v["phone"]["account"].is_null() && v["chain"]["chain_id"].is_null());
        assert_eq!(v["phone"]["photos"], 3);
        assert!(ct_eq("abc", "abc") && !ct_eq("abc", "abd") && !ct_eq("abc", "ab"));
        let r = Request {
            headers: vec![("cookie".into(), "a=1; alp_console=xyz".into())],
            ..Request::default()
        };
        assert_eq!(cookie(&r, COOKIE), Some("xyz"));
    }

    pub(super) fn call(l: &Arc<Live>, method: &str, path: &str, body: &str) -> (u16, Value) {
        let r = l.handle(&Request {
            method: method.into(),
            path: format!("{PREFIX}{path}"),
            body: body.as_bytes().to_vec().into(),
            ..Request::default()
        });
        (r.status, serde_json::from_slice(&r.body).unwrap())
    }

    /// `console/signin` with the right password, with the session cookie
    /// `cookie` if given; the new session's cookie value.
    fn signin_with(l: &Arc<Live>, cookie: Option<&str>) -> String {
        let headers = cookie
            .map(|c| vec![("cookie".to_string(), format!("{COOKIE}={c}"))])
            .unwrap_or_default();
        let r = l.handle(&Request {
            method: "POST".into(),
            path: format!("{PREFIX}console/signin"),
            body: br#"{"password": "right password"}"#.to_vec().into(),
            headers,
            ..Request::default()
        });
        assert_eq!(r.status, 200);
        r.headers
            .iter()
            .find(|(k, _)| *k == "Set-Cookie")
            .and_then(|(_, v)| {
                v.split(';')
                    .next()?
                    .split_once('=')
                    .map(|(_, t)| t.to_string())
            })
            .expect("a session cookie")
    }

    /// Owner report 0.2.92: formatting a disk in Settings went back to the
    /// name page after the slide, every time. The screen asks the password
    /// (`console/signin`) between the estimate (which gives the
    /// confirmation) and `disks/format`; that sign-in cleared every
    /// confirmation, so the format always answered `confirm_stale`. Asked
    /// again by the signed-in session, the confirmation stays; any other
    /// sign-in still clears it.
    #[test]
    fn a_password_asked_again_keeps_the_format_confirmation() {
        let l = live("signin-again");
        let first = signin_with(&l, None);
        let c = lock(&l.confirms).issue("sdz-1", "sdz-1".into()).unwrap();
        let second = signin_with(&l, Some(&first));
        assert!(lock(&l.confirms).take("sdz-1", "sdz-1", &c));
        // Again with the cookie of that answer.
        let c = lock(&l.confirms).issue("sdz-1", "sdz-1".into()).unwrap();
        signin_with(&l, Some(&second));
        assert!(lock(&l.confirms).take("sdz-1", "sdz-1", &c));
        // Someone signing in without the session: cleared.
        let c = lock(&l.confirms).issue("sdz-1", "sdz-1".into()).unwrap();
        signin_with(&l, None);
        assert!(!lock(&l.confirms).take("sdz-1", "sdz-1", &c));
        // A session that is not the current one any more: cleared too.
        assert_eq!(first, second);
        let c = lock(&l.confirms).issue("sdz-1", "sdz-1".into()).unwrap();
        signin_with(&l, Some(&first));
        assert!(!lock(&l.confirms).take("sdz-1", "sdz-1", &c));
    }

    /// Review 2026-12-25, R3: a disk that hangs in the state answer. The
    /// first question waits its time, the next ones get the last answer at
    /// once, and it is one thread that hangs, not one for each question.
    #[test]
    fn a_hanging_disk_does_not_pile_up_state_questions() {
        static HANG: Mutex<()> = Mutex::new(());
        static HANG2: Mutex<()> = Mutex::new(());
        use std::sync::atomic::AtomicU8;
        static ASKED: AtomicU8 = AtomicU8::new(0);
        fn hangs() -> bool {
            ASKED.fetch_add(1, Ordering::SeqCst);
            let _wait = lock(&HANG);
            true
        }
        let l = live("state-hangs");
        assert_eq!(call(&l, "GET", "state", "").1["stale_seconds"], Value::Null);
        // The state's own thread stands still from now on.
        let hang = lock(&HANG);
        let me = Arc::clone(&l);
        l.states[1].ask(Duration::ZERO, Duration::from_millis(1), move || {
            hangs();
            me.whole(true)
        });
        let (status, _) = call(&l, "GET", "state", "");
        assert_eq!(status, 200);
        let t = Instant::now();
        for _ in 0..20 {
            let (status, v) = call(&l, "GET", "state", "");
            assert_eq!((status, &v["api"]), (200, &json!(1)));
            assert!(v["stale_seconds"].is_u64());
        }
        assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
        // The Secret folder's part is of now: an old "none" made the page
        // ask to make a folder that was there (owner report 0.3.65).
        let mut old = json!({"secret": {"phase": "old"}});
        l.fresh_secret(&mut old);
        assert_eq!(old["secret"]["phase"], "none");
        let mut other = json!({"secret": null});
        l.fresh_secret(&mut other);
        assert!(other["secret"].is_null(), "not for this screen");
        // Nor is an old one passed off as new when that part hangs too.
        let stuck = lock(&HANG2);
        l.secret_now
            .ask(Duration::ZERO, Duration::from_millis(1), || {
                let _wait = lock(&HANG2);
                Whole {
                    v: Value::Null,
                    by: None,
                }
            });
        let mut old = json!({"secret": {"phase": "old"}});
        l.fresh_secret(&mut old);
        assert!(old["secret"].is_null());
        drop(stuck);
        assert_eq!(ASKED.load(Ordering::SeqCst), 1);
        drop(hang);
        // On a busy machine the thread that hung needs a while to finish.
        let t = Instant::now();
        while !call(&l, "GET", "state", "").1["stale_seconds"].is_null() {
            assert!(t.elapsed() < Duration::from_secs(60), "still stale");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Review 2026-12-25, R4: the gallery gets the session once, when it is
    /// loaded; a password question (format, delete, Terminal) made a new one,
    /// and nginx then refused every picture. The session that asks again
    /// keeps its own; after a lock or from elsewhere there is a new one.
    #[test]
    fn a_password_asked_again_keeps_the_session_of_the_loaded_gallery() {
        let l = live("signin-gallery");
        // The cookie check of `console_open`, which the gallery gate uses.
        let gate = |cookie: &str| {
            let req = Request {
                headers: vec![("cookie".into(), format!("{COOKIE}={cookie}"))],
                ..Request::default()
            };
            l.same_session(&req)
        };
        let gallery = signin_with(&l, None);
        assert!(gate(&gallery));
        assert_eq!(signin_with(&l, Some(&gallery)), gallery);
        assert!(gate(&gallery));
        // Another sign-in ends it.
        assert_ne!(signin_with(&l, None), gallery);
        assert!(!gate(&gallery));
        // So does a lock: the next sign-in never brings an old one back.
        let now = signin_with(&l, None);
        lock(&l.console).token = None;
        assert_ne!(signin_with(&l, Some(&now)), now);
        assert!(!gate(&now));
    }

    /// Owner report 0.2.92: the photo disk stayed locked after every
    /// restart. The native screen's lock screen sends the password to
    /// `console/signin`, which only checked it; the index (with the
    /// archive's key) opened only through `unlock`. A locked index now
    /// opens on sign-in.
    #[test]
    fn signing_in_opens_a_locked_index() {
        assert!(signin_unlocks(true, "locked", false));
        for state in ["open", "setup"] {
            assert!(!signin_unlocks(true, state, false), "{state}");
        }
        assert!(!signin_unlocks(false, "locked", false), "no real index");
        // "Encrypt later" unmounts the index while it runs: only a check.
        assert!(!signin_unlocks(true, "locked", true), "encrypting");
    }

    fn signin_req(pw: &str) -> Request {
        Request {
            method: "POST".into(),
            path: format!("{PREFIX}console/signin"),
            body: format!(r#"{{"password": "{pw}"}}"#).into_bytes().into(),
            ..Request::default()
        }
    }

    /// Review 2026-12-17: an index that does not open for another reason
    /// than the password (damaged, mount failed) must not lock the owner
    /// out of the console; the password answers stay as they are.
    #[test]
    fn sign_in_opens_the_console_when_the_index_cannot_open() {
        let l = live("signin-fallback");
        let broken = || -> Result<Response, Fail> {
            Err(Fail::new("index.failed", "The index could not be opened."))
        };
        let r = l
            .signin_then(&signin_req("right password"), Some(&broken))
            .expect("the console opens");
        assert_eq!(r.status, 200);
        assert!(r.headers.iter().any(|(k, _)| *k == "Set-Cookie"));
        // The password is still checked on the way.
        let e = l
            .signin_then(&signin_req("wrong"), Some(&broken))
            .unwrap_err();
        assert_eq!(e.key, "password.wrong");
        // Its own answers pass through, without a second check.
        for key in [
            "password.wrong",
            "password.wait",
            "encrypt.running",
            "index.busy",
        ] {
            let own = || -> Result<Response, Fail> { Err(Fail::new(key, "x")) };
            let e = l
                .signin_then(&signin_req("right password"), Some(&own))
                .unwrap_err();
            assert_eq!(e.key, key);
        }
        assert!(signin_falls_back("index.failed") && signin_falls_back("index.missing"));
    }

    /// Review 2026-12-17: wrong passwords on sign-in and on unlock share one
    /// back-off, so the new way into the index cannot be used to guess.
    #[test]
    fn wrong_sign_ins_and_unlocks_share_one_wait() {
        let l = live("signin-tries");
        for _ in 0..5 {
            assert_eq!(
                key(&call(
                    &l,
                    "POST",
                    "console/signin",
                    r#"{"password": "wrong"}"#
                )),
                (403, Some("password.wrong"))
            );
        }
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "unlock",
                r#"{"password": "right password"}"#
            )),
            (429, Some("password.wait"))
        );
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "console/signin",
                r#"{"password": "right password"}"#
            )),
            (429, Some("password.wait"))
        );
    }

    /// First start, password typed but not sent yet (0.2.87 order): the
    /// Where page's disk list answers, like the install disk list, while
    /// making the archive still needs the password (laptop report 0.2.88:
    /// "type your password first" on the disk step).
    #[test]
    fn the_disk_list_answers_before_the_password_is_set() {
        let d = std::env::temp_dir().join(format!("alpd-chain-setup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let l = Arc::new(Live::new(chain::Store::new(d)));
        // No password on the test machine: alpd's own first-start state.
        assert_eq!(index::lock_state(), "setup");
        let (s, v) = call(&l, "GET", "archive/candidates", "");
        assert_eq!(s, 200, "{v}");
        assert!(v["candidates"].is_array(), "{v}");
        let (s, v) = call(&l, "POST", "archive/create", r#"{"partuuid":"x"}"#);
        assert_eq!((s, v["error"]["key"].as_str()), (409, Some("locked")));
    }

    #[test]
    fn install_lists_answer_only_in_setup_or_when_open() {
        assert!(setup_or_open(true, "setup").is_ok());
        assert!(setup_or_open(true, "open").is_ok());
        assert_eq!(setup_or_open(true, "locked").unwrap_err().key, "locked");
        assert!(
            setup_or_open(false, "locked").is_ok(),
            "no index: tests and dev"
        );
    }

    /// The three-word check of a new install's words cannot be skipped
    /// (0.3): refused before any words are looked at.
    #[test]
    fn install_words_commit_refuses_skipping_the_check() {
        let l = live("plain");
        let req = |body: &str| Request {
            method: "POST".into(),
            path: format!("{PREFIX}install/words/commit"),
            body: body.as_bytes().to_vec().into(),
            ..Request::default()
        };
        let e = l
            .install_words_commit(&req(r#"{"skip_check": true}"#))
            .unwrap_err();
        assert_eq!(e.key, "recovery.check_required");
        let e = l
            .install_words_commit(&req(r#"{"skip_check": true, "words": {}}"#))
            .unwrap_err();
        assert_eq!(e.key, "recovery.check_required");
        let e = l.install_words_commit(&req("{}")).unwrap_err();
        assert_eq!(e.key, "request.json", "words are required");
    }

    /// Setup v3: the helper closes every alp-index / alp-pool-* mapping,
    /// so every install-target call needs the stick still in setup (no
    /// password of its own); locked or open is refused (review blocker 2).
    #[test]
    fn install_target_calls_only_while_the_stick_is_in_setup() {
        for path in [
            "install/prepare",
            "install/words",
            "install/words/commit",
            "install/finish",
        ] {
            assert!(INSTALL_TARGET.contains(&path), "{path}");
        }
        assert!(stick_in_setup(true, "setup").is_ok());
        for st in ["locked", "open"] {
            assert_eq!(
                stick_in_setup(true, st).unwrap_err().key,
                "install.stick_set_up",
                "{st}"
            );
        }
        assert!(
            stick_in_setup(false, "open").is_ok(),
            "no index: tests and dev"
        );
    }

    /// No pairing QR without an open archive: nothing would answer the
    /// phone (laptop report 0.2.88).
    #[test]
    fn no_pairing_code_without_an_open_archive() {
        let l = live("pair-no-archive");
        let (s, v) = call(&l, "POST", "pair/open", "{}");
        assert_eq!(
            (s, v["error"]["key"].as_str()),
            (409, Some("pair.no_archive")),
            "{v}"
        );
    }

    /// Not a check: how long one `GET state` takes (the screen asks every
    /// 2 s). Run by hand: `cargo test -p alp-core --lib --release
    /// state_poll_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn state_poll_cost() {
        let l = live("poll-cost");
        let _ = l.state(true);
        let n = 200;
        let t = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(l.state(true));
        }
        eprintln!("state(): {:?} per call", t.elapsed() / n);
    }

    /// Owner's 0.2.95 test: no pairing code while the photo service is
    /// still starting; the pairing pages say so and ask again.
    #[test]
    fn no_pairing_code_before_the_gallery_is_ready() {
        let l = live("pair-gallery");
        lock(&l.immich).state = json!({"state": "starting"});
        let (s, v) = call(&l, "POST", "pair/open", "{}");
        assert_eq!(
            (s, v["error"]["key"].as_str()),
            (409, Some("pair.gallery_starting")),
            "{v}"
        );
        assert_eq!(
            l.state(true)["pairing"]["wait"]["key"],
            "pair.gallery_starting"
        );
        let key =
            |paused, gallery: Value, pw| gallery_wait(paused, &gallery, pw, false).map(|f| f.key);
        let ready = json!({"state": "ready"});
        assert_eq!(key(false, ready.clone(), true), None);
        // Up, but the family account is not ready yet.
        assert_eq!(
            key(false, ready.clone(), false),
            Some("pair.gallery_starting")
        );
        // The password was refused: said, not "still starting" for good.
        assert_eq!(
            gallery_wait(false, &ready, false, true).map(|f| f.key),
            Some("pair.password_late")
        );
        assert!(gallery_wait(false, &ready, true, true).is_none());
        assert_eq!(key(true, ready, true), Some("space.full"));
        // The old gallery waits for an answer: not "still starting" for good.
        let ask = json!({"state": "starting", "restoring": true, "restore_ask": true});
        assert_eq!(key(false, ask, false), Some("pair.gallery_ask"));
        for k in [
            "space.full",
            "pair.gallery_ask",
            "pair.gallery_stopped",
            "pair.password_late",
        ] {
            assert_eq!(status_for(k), 409);
        }
        for bad in [
            json!({"state": "failed"}),
            json!({"state": "starting", "stuck": true}),
        ] {
            assert_eq!(key(false, bad, false), Some("pair.gallery_stopped"));
        }
    }

    /// The approved phone gets its sign-in over the pinned connection.
    #[test]
    fn an_approved_phone_gets_its_sign_in_once_the_password_is_made() {
        let mut v = json!({"state": "approved"});
        approved_extras(&mut v, &json!({"state": "ready"}), Some("cake-1234"));
        assert_eq!(v["sign_in"]["password"], "cake-1234");
        assert_eq!(v["sign_in"]["email"], immich::FAMILY_EMAIL);
        assert_eq!(v["photo_service"], "ready");
        let mut v = json!({"state": "approved"});
        approved_extras(&mut v, &Value::Null, None);
        assert!(v.get("sign_in").is_none());
        assert_eq!(v["photo_service"], "unknown");
    }

    /// The gallery proxy's question: never answered to a browser (it sends
    /// `Sec-Fetch-Site` or `Origin`), only to GET, and without a family
    /// key there is nothing to give (the test machine has none).
    #[test]
    fn the_gallery_gate_refuses_browsers_and_gives_no_key_without_one() {
        let l = live("gate");
        let ask = |method: &str, headers: Vec<(String, String)>| {
            l.handle(&Request {
                method: method.into(),
                path: format!("{PREFIX}gallery/gate"),
                headers,
                ..Request::default()
            })
        };
        for r in [
            ask("GET", vec![]),
            ask("POST", vec![]),
            ask("GET", vec![("sec-fetch-site".into(), "same-origin".into())]),
            ask(
                "GET",
                vec![("origin".into(), "http://127.0.0.1:8411".into())],
            ),
        ] {
            assert_eq!(r.status, 401);
            assert!(r.headers.iter().all(|(k, _)| !k.starts_with("X-Alp-")));
        }
        let f = l.state(true)["features"].clone();
        assert!(f.as_array().unwrap().contains(&json!("gallery_session")));
        assert_eq!(l.state(true)["immich"]["gallery_url"], Value::Null);
    }

    /// The system log: only for a signed-in console, only the starts kept.
    #[test]
    fn the_system_log_is_read_signed_in_and_only_the_starts_kept() {
        let l = live("system-log");
        let ask = |method: &str, path: &str, q: &str| {
            l.handle(&Request {
                method: method.into(),
                path: format!("{PREFIX}{path}"),
                query: q.into(),
                body: b"{}".to_vec().into(),
                ..Request::default()
            })
        };
        assert_eq!(ask("GET", "log/system", "start=5").status, 400);
        assert_eq!(ask("GET", "log/system", "start=x").status, 400);
        assert_eq!(ask("POST", "log/system", "").status, 405);
        assert_eq!(ask("GET", "report/save", "").status, 405);
        // No report drive on the test machine: it says so.
        assert_eq!(ask("GET", "log/system", "start=1").status, 404);
        assert_eq!(ask("POST", "report/save", "").status, 404);
        // A disk that is not a name is refused before anything is gathered.
        let r = l.handle(&Request {
            method: "POST".into(),
            path: format!("{PREFIX}report/save"),
            body: br#"{"media": 7}"#.to_vec().into(),
            ..Request::default()
        });
        assert_eq!(r.status, 400);
        assert!(features().contains(&"system_log"));
    }

    /// The gallery's Delete (owner, 2026-12-23): only DELETE, never "for
    /// good", 1 to 1000 ids, and the answer in the photo service's shape.
    #[test]
    fn the_gallery_delete_only_moves_to_the_trash() {
        let l = live("gallery-trash");
        let ask = |method: &str, body: &str| {
            l.handle(&Request {
                method: method.into(),
                path: format!("{PREFIX}gallery/trash"),
                body: body.as_bytes().to_vec().into(),
                ..Request::default()
            })
        };
        assert_eq!(ask("GET", "").status, 405);
        assert_eq!(ask("POST", r#"{"ids":["a"]}"#).status, 405);
        for forced in [
            r#"{"ids":["a"],"force":true}"#,
            r#"{"ids":["a"],"force":"yes"}"#,
        ] {
            let r = ask("DELETE", forced);
            assert_eq!(r.status, 403, "{forced}");
            let v: Value = serde_json::from_slice(&r.body).unwrap();
            assert!(v["message"].as_str().unwrap().contains("recycle bin"));
        }
        assert_eq!(ask("DELETE", r#"{"ids":[]}"#).status, 400);
        assert_eq!(ask("DELETE", r#"{"ids":[1,"a"]}"#).status, 400);
        assert_eq!(ask("DELETE", "not json").status, 400);
        let many = json!({"ids": vec!["a"; 1001]}).to_string();
        assert_eq!(ask("DELETE", &many).status, 400);
        // No photo service on the test machine: it says so, nothing more.
        let r = ask("DELETE", r#"{"ids":["a"],"force":false}"#);
        assert_eq!(r.status, 502);
    }

    /// The recycle bin in Files (demo 0.38): Restore takes only the photo
    /// service's ids, 1 to 1000, and only POST; the list only GET.
    #[test]
    fn the_recycle_bin_restores_only_real_ids() {
        let l = live("bin-restore");
        let id = "00000000-0000-4000-8000-000000000001";
        assert_eq!(call(&l, "GET", "gallery/trash/restore", "").0, 405);
        assert_eq!(call(&l, "POST", "gallery/trash/list", "{}").0, 405);
        for bad in [
            json!({}),
            json!({"ids": []}),
            json!({"ids": ["../../etc"]}),
            json!({"ids": [id, 1]}),
            json!({"ids": vec![id; 1001]}),
        ] {
            let (s, _) = call(&l, "POST", "gallery/trash/restore", &bad.to_string());
            assert_eq!(s, 400, "{bad}");
        }
    }

    /// ADR 0058: nothing happens to a disk without a sign-in, the password
    /// and a confirmation of this very disk.
    #[test]
    fn a_second_disk_needs_an_archive_the_password_and_the_confirm() {
        let l = live("disk-add");
        let (s, v) = call(&l, "GET", "archive/disk/add", "");
        assert_eq!((s, v["can"].as_bool()), (200, Some(false)));
        assert_eq!(v["why"]["key"], "disk_add.folder");
        assert!(l.state(true)["archive"]["adding"].is_null());
        let b = |pw: &str| {
            json!({"disk_id": "sdb-7", "partuuids": ["u"], "confirm": "0".repeat(32),
                   "password": pw, "erase": true, "os_erase": true})
            .to_string()
        };
        assert_eq!(
            key(&call(&l, "POST", "archive/disk/add", &b("no"))).1,
            Some("password.wrong")
        );
        assert_eq!(
            key(&call(&l, "POST", "archive/disk/add", &b("right password"))).1,
            Some("format.confirm_stale")
        );
        assert_eq!(
            key(&call(&l, "POST", "archive/disk/add/check", &b(""))).1,
            Some("disk_add.folder")
        );
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "archive/disk/add/leave",
                r#"{"password": "right password"}"#
            ))
            .1,
            Some("disk_add.none")
        );
        assert_eq!(call(&l, "GET", "archive/disk/add/leave", "").0, 405);
        // Going on with one disk: the password first, then a disk that is lost.
        for (pw, why) in [
            ("no", "password.wrong"),
            ("right password", "disk_add.folder"),
        ] {
            let b = json!({"password": pw, "lost": "u"}).to_string();
            let said = call(&l, "POST", "archive/disk/alone", &b);
            assert_eq!(key(&said).1, Some(why));
        }
        // Also with the newest photos given up: only a disk that is gone.
        let b = json!({"password": "right password", "lost": "u", "accept_loss": true});
        assert_eq!(
            key(&call(&l, "POST", "archive/disk/alone", &b.to_string())).1,
            Some("disk_add.disks_changed")
        );
        assert_eq!(call(&l, "GET", "archive/disk/alone", "").0, 405);
        assert!(lock(&l.archive_job).is_none(), "no job was started");
        let locked = Live::new(chain::Store::new(
            std::env::temp_dir().join("alpd-add-locked"),
        ));
        assert_eq!(
            key(&call(&locked, "GET", "archive/disk/add", "")).1,
            Some("locked")
        );
    }

    #[test]
    fn chain_round_trip_and_errors() {
        let l = live("a");
        assert_eq!(call(&l, "GET", "chain/code", "").0, 404);
        let (s, c) = call(&l, "POST", "chain/create", "{}");
        assert_eq!(s, 200);
        assert_eq!(c["words"].as_array().unwrap().len(), 8);
        assert!(c["qr_svg"].as_str().unwrap().starts_with("<svg"));
        let (s, e) = call(&l, "POST", "chain/create", "{}");
        assert_eq!((s, e["error"]["key"].as_str()), (409, Some("chain.exists")));
        let (s, again) = call(&l, "GET", "chain/code", "");
        assert_eq!((s, &again["words"]), (200, &c["words"]));
        assert_eq!(call(&l, "POST", "chain/leave", "{}").0, 200);
        let join = json!({"qr_text": c["qr_text"]}).to_string();
        let (s, j) = call(&l, "POST", "chain/join", &join);
        assert_eq!((s, &j["chain_id"]), (200, &c["chain_id"]));
        call(&l, "POST", "chain/leave", "{}");
        let (s, e) = call(&l, "POST", "chain/join", r#"{"words": ["abandon"]}"#);
        assert_eq!(
            (s, e["error"]["key"].as_str()),
            (400, Some("chain.word_count"))
        );
    }

    const RECOVERY15: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon address";
    const CHAIN8: &str = "abandon abandon abandon abandon abandon abandon abandon ability";

    pub(super) fn key(v: &(u16, Value)) -> (u16, Option<&str>) {
        (v.0, v.1["error"]["key"].as_str())
    }

    #[test]
    fn reopen_needs_words_and_a_reopen_plan() {
        let l = live("reopen");
        assert_eq!(
            key(&call(&l, "POST", "archive/reopen-pool", "{}")).1,
            Some("request.json")
        );
        // No installer seed with `reopen = true` on this machine.
        let j = json!({"words": RECOVERY15}).to_string();
        assert_eq!(
            key(&call(&l, "POST", "archive/reopen-pool", &j)).1,
            Some("archive.no_pool_plan")
        );
        assert_eq!(key(&call(&l, "GET", "archive/reopen-pool", "")).0, 405);
        // With the old ALP-OS Password instead (ADR 0041): text only, and
        // nothing is checked without a plan to reopen.
        let j = json!({"password": 5}).to_string();
        assert_eq!(
            key(&call(&l, "POST", "archive/reopen-pool", &j)).1,
            Some("request.json")
        );
        let j = json!({"password": "Old-password-1"}).to_string();
        assert_eq!(
            key(&call(&l, "POST", "archive/reopen-pool", &j)).1,
            Some("archive.no_pool_plan")
        );
        // The words with this system's password (restore screen): text
        // only, checked before anything else.
        let j = json!({"words": RECOVERY15, "password": 5}).to_string();
        assert_eq!(
            key(&call(&l, "POST", "archive/reopen-pool", &j)).1,
            Some("request.json")
        );
        let j = json!({"words": RECOVERY15, "password": "New-password-1"}).to_string();
        assert_eq!(
            key(&call(&l, "POST", "archive/reopen-pool", &j)).1,
            Some("archive.no_pool_plan")
        );
    }

    #[test]
    fn test_old_reads_only_named_disks() {
        let l = live("test-old");
        assert_eq!(
            key(&call(&l, "POST", "archive/test-old", "{}")).1,
            Some("request.json")
        );
        let j = json!({"disk": "sdz", "password": 5}).to_string();
        assert_eq!(
            key(&call(&l, "POST", "archive/test-old", &j)).1,
            Some("request.json")
        );
        // Never a path: only a kernel disk name reaches cryptsetup.
        for disk in ["../sda", "sda/sda1", ""] {
            let j = json!({"disk": disk, "password": "Old-password-1"}).to_string();
            assert_eq!(
                key(&call(&l, "POST", "archive/test-old", &j)).1,
                Some("archive.failed"),
                "{disk}"
            );
        }
        assert_eq!(key(&call(&l, "GET", "archive/test-old", "")).0, 405);
    }

    #[test]
    fn codes_are_told_apart_by_word_count() {
        let l = live("codes");
        // A recovery code in the chain field.
        let j = json!({"words": [RECOVERY15]}).to_string();
        assert_eq!(
            key(&call(&l, "POST", "chain/join", &j)),
            (400, Some("chain.recovery_code"))
        );
        // A chain code in the recovery field.
        let rec = |code: &str, pp: &str| {
            json!({"partuuid": "x", "recovery_key": code, "passphrase": pp}).to_string()
        };
        assert_eq!(
            key(&call(&l, "POST", "archive/recover", &rec(CHAIN8, ""))),
            (400, Some("recovery.chain_code"))
        );
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "archive/recover",
                &rec("abandon abandon", "")
            )),
            (400, Some("recovery.word_count"))
        );
        assert_eq!(
            key(&call(&l, "POST", "archive/recover", &rec("hello", ""))),
            (400, Some("recovery.format"))
        );
        let typo = RECOVERY15.replacen("abandon", "abandn", 1);
        let (s, e) = call(&l, "POST", "archive/recover", &rec(&typo, ""));
        assert_eq!((s, e["error"]["index"].as_u64()), (400, Some(1)));
        let bad = RECOVERY15.replace("address", "abandon");
        assert_eq!(
            key(&call(&l, "POST", "archive/recover", &rec(&bad, ""))),
            (400, Some("recovery.checksum"))
        );
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "archive/recover",
                &rec(RECOVERY15, "short")
            )),
            (400, Some("recovery.passphrase"))
        );
    }

    use std::sync::atomic::AtomicU8;
    /// The test store: 0 none, 1 a code, 2 a code and a pending one.
    static STORE: AtomicU8 = AtomicU8::new(0);
    const TEST_STORE: RecoveryStore = RecoveryStore {
        has: || STORE.load(Ordering::SeqCst) > 0,
        bind: |_| {
            STORE.fetch_max(1, Ordering::SeqCst);
            STORE.store(STORE.load(Ordering::SeqCst) | 2, Ordering::SeqCst);
            Ok(())
        },
        commit: || {
            STORE.store(1, Ordering::SeqCst);
            Ok(())
        },
        cancel: || {
            STORE.fetch_and(1, Ordering::SeqCst);
        },
        check_drop: || Ok(()),
        check_write: |_| Ok(()),
    };

    // ------------------------------------------- password change (ADR 0054)

    const CHANGE_WORDS: [&str; 12] = [
        "legal", "winner", "thank", "year", "wave", "sausage", "worth", "useful", "legal",
        "winner", "thank", "yellow",
    ];

    fn change_live(name: &str, pwc: PasswordChange) -> Arc<Live> {
        Arc::new(Live {
            pwc,
            rec: RecoveryStore {
                has: || true,
                ..TEST_STORE
            },
            ..Arc::try_unwrap(live(name)).ok().unwrap()
        })
    }

    fn words_check(typed: &[(usize, &str)]) -> bool {
        let words: Vec<String> = CHANGE_WORDS.iter().map(|w| w.to_string()).collect();
        alp_live::wordcheck::Check::make("pool:t", &words, [9; 32]).verify(typed)
    }

    /// The body never carries a secret that was sent.
    fn no_secret(v: &(u16, Value), secrets: &[&str]) {
        let text = v.1.to_string();
        for s in secrets {
            assert!(!text.contains(s), "secret in the answer: {text}");
        }
    }

    static WORDS_APPLIED: Mutex<Vec<(String, Option<String>)>> = Mutex::new(Vec::new());

    #[test]
    fn password_change_with_three_words() {
        let l = change_live(
            "pwc-words",
            PasswordChange {
                mode: |_| Ok(index::ChangeMode::Words),
                words: words_check,
                all: |_| panic!("not in words mode"),
                apply: |new, cur| {
                    lock(&WORDS_APPLIED).push((new.into(), cur.map(str::to_string)));
                    Ok(())
                },
            },
        );
        let ask = call(&l, "GET", "password/change", "");
        assert_eq!(ask.0, 200);
        assert_eq!(ask.1["mode"], "words");
        assert_eq!(ask.1["words"], 12);
        assert_eq!(ask.1["passphrase"], false);
        let pos: Vec<usize> = ask.1["positions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_u64().unwrap() as usize)
            .collect();
        assert_eq!(pos.len(), 3);
        assert!(pos.iter().all(|p| (1..=12).contains(p)));
        // The same positions on the next look (no shopping for others).
        assert_eq!(
            call(&l, "GET", "password/change", "").1["positions"],
            ask.1["positions"]
        );
        let body = |words: Value, new: &str, confirm: &str| {
            json!({"words": words, "new_password": new, "confirm": confirm}).to_string()
        };
        let right: serde_json::Map<String, Value> = pos
            .iter()
            .map(|p| (p.to_string(), json!(CHANGE_WORDS[p - 1])))
            .collect();
        let new = "my new secret pw";
        // The new password twice, by the rules.
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "password/change",
                &body(json!(right), new, "other one!")
            )),
            (400, Some("password.mismatch"))
        );
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "password/change",
                &body(json!(right), "short", "short")
            ))
            .1,
            Some("password.too_short")
        );
        // A right word at the wrong position, and a wrong word.
        let mut shifted = serde_json::Map::new();
        for (i, p) in pos.iter().enumerate() {
            let other = if i == 0 { (p % 12) + 1 } else { *p };
            shifted.insert(p.to_string(), json!(CHANGE_WORDS[other - 1]));
        }
        if CHANGE_WORDS[pos[0] % 12] != CHANGE_WORDS[pos[0] - 1] {
            let r = call(
                &l,
                "POST",
                "password/change",
                &body(json!(shifted), new, new),
            );
            assert_eq!(key(&r), (403, Some("password.words_wrong")));
            no_secret(&r, &[new]);
        }
        let mut wrong = right.clone();
        wrong.insert(pos[1].to_string(), json!("zoo"));
        let r = call(&l, "POST", "password/change", &body(json!(wrong), new, new));
        assert_eq!(key(&r).1, Some("password.words_wrong"));
        no_secret(&r, &[new, "zoo"]);
        assert!(lock(&WORDS_APPLIED).is_empty());
        // Wrong answers keep the positions.
        assert_eq!(
            call(&l, "GET", "password/change", "").1["positions"],
            ask.1["positions"]
        );
        // Right: applied without the old password; the positions are new
        // for the next change.
        let r = call(&l, "POST", "password/change", &body(json!(right), new, new));
        assert_eq!(r.0, 200, "{:?}", r.1);
        assert_eq!(*lock(&WORDS_APPLIED), [(new.to_string(), None)]);
        assert!(lock(&l.change_ask).is_none());
        // Without a fresh look there are no positions to answer.
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "password/change",
                &body(json!(right), new, new)
            ))
            .1,
            Some("password.change_again")
        );
    }

    #[test]
    fn password_change_words_are_rate_limited_like_passwords() {
        let l = change_live(
            "pwc-limit",
            PasswordChange {
                mode: |_| Ok(index::ChangeMode::Words),
                words: words_check,
                all: |_| panic!("not in words mode"),
                apply: |_, _| panic!("never right here"),
            },
        );
        let _ = call(&l, "GET", "password/change", "");
        let b = json!({"words": {"1": "zoo", "2": "zoo", "3": "zoo"},
                       "new_password": "my new secret pw", "confirm": "my new secret pw"})
        .to_string();
        for _ in 0..5 {
            assert_eq!(
                key(&call(&l, "POST", "password/change", &b)).1,
                Some("password.words_wrong")
            );
        }
        let r = call(&l, "POST", "password/change", &b);
        assert_eq!(key(&r), (429, Some("password.wait")));
        // The same back-off as the password itself.
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "password/check",
                r#"{"password": "right password"}"#
            ))
            .1,
            Some("password.wait")
        );
    }

    static PW_APPLIED: Mutex<Vec<(String, Option<String>)>> = Mutex::new(Vec::new());

    #[test]
    fn password_change_with_the_current_password() {
        let l = change_live(
            "pwc-password",
            PasswordChange {
                mode: |_| Ok(index::ChangeMode::Password),
                words: |_| panic!("not in password mode"),
                all: |_| panic!("not in password mode"),
                apply: |new, cur| {
                    lock(&PW_APPLIED).push((new.into(), cur.map(str::to_string)));
                    Ok(())
                },
            },
        );
        let ask = call(&l, "GET", "password/change", "");
        assert_eq!(ask.1["mode"], "password");
        assert!(ask.1.get("positions").is_none());
        let b = |pw: &str| {
            json!({"password": pw, "new_password": "my new secret pw",
                   "confirm": "my new secret pw"})
            .to_string()
        };
        let r = call(&l, "POST", "password/change", &b("not it at all"));
        assert_eq!(key(&r).1, Some("password.wrong"));
        no_secret(&r, &["not it at all", "my new secret pw"]);
        // Words do not replace the password in this mode.
        let w = json!({"words": {"1": "legal"}, "new_password": "my new secret pw",
                       "confirm": "my new secret pw"})
        .to_string();
        assert_eq!(
            key(&call(&l, "POST", "password/change", &w)).1,
            Some("request.json")
        );
        assert_eq!(
            call(&l, "POST", "password/change", &b("right password")).0,
            200
        );
        assert_eq!(
            *lock(&PW_APPLIED),
            [(
                "my new secret pw".to_string(),
                Some("right password".to_string())
            )]
        );
    }

    static ALL_APPLIED: Mutex<Vec<(String, Option<String>)>> = Mutex::new(Vec::new());

    #[test]
    fn password_change_of_an_older_archive_asks_for_all_the_words() {
        let l = change_live(
            "pwc-all",
            PasswordChange {
                mode: |_| Ok(index::ChangeMode::WordsAll),
                words: |_| panic!("no check in words_all mode"),
                // The secret of CHANGE_WORDS with no passphrase opens.
                all: |secret| {
                    let words: Vec<String> = CHANGE_WORDS.iter().map(|w| w.to_string()).collect();
                    Ok(*recovery::parse(&words).unwrap().unlock_secret("") == *secret)
                },
                apply: |new, cur| {
                    lock(&ALL_APPLIED).push((new.into(), cur.map(str::to_string)));
                    Ok(())
                },
            },
        );
        let ask = call(&l, "GET", "password/change", "");
        assert_eq!(ask.1["mode"], "words_all");
        assert!(ask.1.get("positions").is_none());
        let all = |words: &[&str]| -> Value {
            words
                .iter()
                .enumerate()
                .map(|(i, w)| ((i + 1).to_string(), json!(w)))
                .collect::<serde_json::Map<_, _>>()
                .into()
        };
        let b = |w: Value| {
            json!({"words": w, "new_password": "my new secret pw", "confirm": "my new secret pw"})
                .to_string()
        };
        // A real code, but not this archive's.
        let other = [
            "abandon", "abandon", "abandon", "abandon", "abandon", "abandon", "abandon", "abandon",
            "abandon", "abandon", "abandon", "about",
        ];
        let r = call(&l, "POST", "password/change", &b(all(&other)));
        assert_eq!(key(&r).1, Some("password.words_wrong"));
        no_secret(&r, &["my new secret pw", "abandon"]);
        assert!(lock(&ALL_APPLIED).is_empty());
        assert_eq!(
            call(&l, "POST", "password/change", &b(all(&CHANGE_WORDS))).0,
            200
        );
        // Or the current password instead.
        let p = json!({"password": "right password", "new_password": "another new pw",
                       "confirm": "another new pw"})
        .to_string();
        assert_eq!(call(&l, "POST", "password/change", &p).0, 200);
        assert_eq!(
            *lock(&ALL_APPLIED),
            [
                ("my new secret pw".to_string(), None),
                (
                    "another new pw".to_string(),
                    Some("right password".to_string())
                )
            ]
        );
    }

    #[test]
    fn no_password_no_change_and_get_only_reads() {
        let l = change_live(
            "pwc-none",
            PasswordChange {
                mode: |_| Ok(index::ChangeMode::NoPassword),
                words: |_| panic!("no"),
                all: |_| panic!("no"),
                apply: |_, _| panic!("no"),
            },
        );
        assert_eq!(
            key(&call(&l, "GET", "password/change", "")),
            (409, Some("password.change_none"))
        );
        let b = json!({"password": "right password", "new_password": "my new secret pw",
                       "confirm": "my new secret pw"})
        .to_string();
        assert_eq!(
            key(&call(&l, "POST", "password/change", &b)).1,
            Some("password.change_none")
        );
        assert_eq!(call(&l, "PUT", "password/change", "{}").0, 405);
    }

    static CHECK_LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

    #[test]
    fn the_words_check_goes_before_a_commit_and_comes_back_after_it() {
        let _events = lock(&RECOVERY_EVENTS);
        let l = Arc::new(Live {
            rec: RecoveryStore {
                has: || false,
                bind: |_| Ok(()),
                commit: || {
                    lock(&CHECK_LOG).push("commit".into());
                    Ok(())
                },
                cancel: || {},
                check_drop: || {
                    lock(&CHECK_LOG).push("drop".into());
                    Ok(())
                },
                check_write: |w| {
                    lock(&CHECK_LOG).push(format!("write {}", w.len()));
                    Ok(())
                },
            },
            ..Arc::try_unwrap(live("rcheck-order")).ok().unwrap()
        });
        let (s, c) = call(
            &l,
            "POST",
            "recovery/create",
            r#"{"password": "right password"}"#,
        );
        assert_eq!(s, 200);
        let m: serde_json::Map<String, Value> = c["check"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| {
                let i = n.as_u64().unwrap() as usize;
                (i.to_string(), c["words"][i - 1].clone())
            })
            .collect();
        let b = json!({ "words": m }).to_string();
        assert_eq!(call(&l, "POST", "recovery/commit", &b).0, 200);
        assert_eq!(*lock(&CHECK_LOG), ["drop", "commit", "write 12"]);
    }

    /// Held by the tests that save recovery words: they share the event log.
    static RECOVERY_EVENTS: Mutex<()> = Mutex::new(());

    fn replaced_events() -> usize {
        events::recent_json()["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "recovery.replace")
            .count()
    }

    /// The first words (setup) raise no warning; replacing them does.
    #[test]
    fn only_replacing_the_words_is_a_warning() {
        static HAS: AtomicU8 = AtomicU8::new(0);
        let _events = lock(&RECOVERY_EVENTS);
        let l = Arc::new(Live {
            rec: RecoveryStore {
                has: || HAS.load(Ordering::SeqCst) == 1,
                bind: |_| Ok(()),
                commit: || {
                    HAS.store(1, Ordering::SeqCst);
                    Ok(())
                },
                cancel: || {},
                check_drop: || Ok(()),
                check_write: |_| Ok(()),
            },
            ..Arc::try_unwrap(live("rfirst")).ok().unwrap()
        });
        let save = |body: &str| {
            let (s, c) = call(&l, "POST", "recovery/create", body);
            assert_eq!(s, 200);
            let m: serde_json::Map<String, Value> = c["check"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| {
                    let i = n.as_u64().unwrap() as usize;
                    (i.to_string(), c["words"][i - 1].clone())
                })
                .collect();
            let answer = json!({"words": m}).to_string();
            assert_eq!(call(&l, "POST", "recovery/commit", &answer).0, 200);
        };
        let before = replaced_events();
        save(r#"{"password": "right password"}"#);
        assert_eq!(replaced_events(), before, "first words: no warning");
        save(r#"{"password": "right password", "replace": true}"#);
        assert_eq!(replaced_events(), before + 1);
    }

    /// Signed out, the state carries only what the lock page's banner shows.
    #[test]
    fn a_locked_state_hides_the_event_details() {
        let mut v = json!({"events": [
            {"at": 1, "kind": "disk.format", "disk": "SanDisk", "size_bytes": 5,
             "mode": "quick", "fs": "exfat", "result": "done", "code": null},
            {"at": 2, "kind": "admin_shell", "disk": "", "size_bytes": 0,
             "mode": null, "fs": null, "result": "started", "code": null}]});
        locked_view(&mut v, &[]);
        assert_eq!(
            v["events"],
            json!([{"at": 2, "kind": "admin_shell", "result": "started"}])
        );
    }

    /// Confirmed, but the old code could not be removed (a disk went away):
    /// the answer says to keep the new words, nothing calls them thrown
    /// away afterwards, and asking again finishes it.
    #[test]
    fn confirmed_words_are_the_ones_to_keep() {
        let _events = lock(&RECOVERY_EVENTS);
        static LEFT: AtomicU8 = AtomicU8::new(1);
        static CANCELS: AtomicU8 = AtomicU8::new(0);
        let l = Arc::new(Live {
            rec: RecoveryStore {
                has: || true,
                bind: |_| Ok(()),
                commit: || match LEFT.load(Ordering::SeqCst) {
                    0 => Ok(()),
                    _ => Err(recovery::OLD_LEFT.into()),
                },
                cancel: || {
                    CANCELS.fetch_add(1, Ordering::SeqCst);
                },
                check_drop: || Ok(()),
                check_write: |_| Ok(()),
            },
            ..Arc::try_unwrap(live("roldleft")).ok().unwrap()
        });
        let new = || {
            let (s, c) = call(
                &l,
                "POST",
                "recovery/create",
                r#"{"password": "right password", "replace": true}"#,
            );
            assert_eq!(s, 200);
            let m: serde_json::Map<String, Value> = c["check"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| {
                    let i = n.as_u64().unwrap() as usize;
                    (i.to_string(), c["words"][i - 1].clone())
                })
                .collect();
            json!({"words": m}).to_string()
        };
        let late = || {
            if let Some(p) = lock(&l.pending_recovery).as_mut() {
                p.made = Instant::now()
                    .checked_sub(RECOVERY_PENDING_FOR + Duration::from_secs(1))
                    .unwrap();
            }
        };
        let right = new();
        let (s, e) = call(&l, "POST", "recovery/commit", &right);
        assert_eq!((s, &e["error"]["key"]), (409, &json!("recovery.old_left")));
        assert!(
            e["error"]["message"]
                .as_str()
                .unwrap()
                .contains("keep the new ones")
        );
        // Late, and asked again with the disk back: finished, not expired.
        late();
        LEFT.store(0, Ordering::SeqCst);
        assert_eq!(call(&l, "POST", "recovery/commit", &right).0, 200);
        // Left alone until its time is over: forgotten without a word.
        LEFT.store(1, Ordering::SeqCst);
        let right = new();
        assert_eq!(call(&l, "POST", "recovery/commit", &right).0, 409);
        late();
        l.expire_pending_recovery();
        assert!(lock(&l.pending_recovery).is_none());
        assert_eq!(CANCELS.load(Ordering::SeqCst), 0);
        assert_eq!(
            key(&call(&l, "POST", "recovery/commit", &right)).1,
            Some("recovery.no_pending")
        );
    }

    /// Review 2026-12-25, R13: writing the disks' key slots took the lock
    /// that the state answer needs, so the screen stood still meanwhile.
    #[test]
    fn making_a_recovery_code_holds_up_neither_the_state_nor_the_lock() {
        static DISK: Mutex<()> = Mutex::new(());
        static AT_DISK: AtomicU8 = AtomicU8::new(0);
        static CANCELS: AtomicU8 = AtomicU8::new(0);
        let l = Arc::new(Live {
            rec: RecoveryStore {
                has: || false,
                bind: |_| {
                    AT_DISK.store(1, Ordering::SeqCst);
                    let _slow = lock(&DISK);
                    Ok(())
                },
                commit: || Ok(()),
                cancel: || {
                    CANCELS.fetch_add(1, Ordering::SeqCst);
                },
                check_drop: || Ok(()),
                check_write: |_| Ok(()),
            },
            ..Arc::try_unwrap(live("rslow")).ok().unwrap()
        });
        let disk = lock(&DISK);
        let l2 = Arc::clone(&l);
        let make = std::thread::spawn(move || {
            call(
                &l2,
                "POST",
                "recovery/create",
                r#"{"password": "right password"}"#,
            )
            .0
        });
        while AT_DISK.load(Ordering::SeqCst) == 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
        let (s, v) = call(&l, "GET", "state", "");
        assert_eq!((s, &v["stale_seconds"]), (200, &Value::Null));
        let t = Instant::now();
        assert_eq!(call(&l, "POST", "console/lock", "{}").0, 200);
        assert!(t.elapsed() < Duration::from_secs(2));
        drop(disk);
        assert_eq!(make.join().unwrap(), 200);
        // The lock came while it was made: nobody can confirm it now.
        for _ in 0..200 {
            if CANCELS.load(Ordering::SeqCst) == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(CANCELS.load(Ordering::SeqCst), 1);
        assert!(lock(&l.pending_recovery).is_none());
    }

    #[test]
    fn recovery_create_needs_the_password_and_two_steps() {
        let _events = lock(&RECOVERY_EVENTS);
        let l = Arc::new(Live {
            rec: TEST_STORE,
            ..Arc::try_unwrap(live("rcreate")).ok().unwrap()
        });
        assert_eq!(
            key(&call(&l, "POST", "recovery/create", "{}")),
            (400, Some("request.json")),
            "no password"
        );
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "recovery/create",
                r#"{"password": "wrong"}"#
            )),
            (403, Some("password.wrong"))
        );
        let pw = r#"{"password": "right password"}"#;
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "recovery/create",
                r#"{"password": "right password", "passphrase": "long enough"}"#
            )),
            (400, Some("recovery.passphrase")),
            "a passphrase only with serious encryption"
        );
        let (s, c) = call(&l, "POST", "recovery/create", pw);
        assert_eq!(s, 200);
        assert_eq!(STORE.load(Ordering::SeqCst), 3);
        // Cancel keeps the old code; a second create needs replace.
        assert_eq!(call(&l, "POST", "recovery/cancel", "{}").0, 200);
        assert_eq!(STORE.load(Ordering::SeqCst), 1);
        assert_eq!(
            key(&call(&l, "POST", "recovery/create", pw)),
            (409, Some("recovery.exists"))
        );
        let (s, c2) = call(
            &l,
            "POST",
            "recovery/create",
            r#"{"password": "right password", "replace": true}"#,
        );
        assert_eq!(s, 200);
        assert_ne!(c["words"], c2["words"]);
        let words: Vec<String> = c2["words"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w.as_str().unwrap().to_string())
            .collect();
        let ask: Vec<usize> = c2["check"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_u64().unwrap() as usize)
            .collect();
        assert_eq!(ask.len(), 3);
        let answer = |good: bool| {
            let m: serde_json::Map<String, Value> = ask
                .iter()
                .map(|&i| {
                    let w = if good {
                        words[i - 1].clone()
                    } else {
                        "zzz".into()
                    };
                    (i.to_string(), Value::from(w))
                })
                .collect();
            json!({"words": m}).to_string()
        };
        assert_eq!(
            key(&call(&l, "POST", "recovery/commit", &answer(false))),
            (422, Some("recovery.commit_wrong"))
        );
        assert_eq!(STORE.load(Ordering::SeqCst), 3, "still pending");
        assert_eq!(call(&l, "POST", "recovery/commit", &answer(true)).0, 200);
        assert_eq!(STORE.load(Ordering::SeqCst), 1);
        // The replacement is in the event log (security review 2026-12-05):
        // the owner can see when the words were changed.
        assert!(
            events::recent_json()["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["kind"] == "recovery.replace" && e["result"] == "done"),
            "replacing the words is logged"
        );
        // The state carries it in the shape the screen's test reads.
        let screen: Value = serde_json::from_str(include_str!(
            "../../alp-screen/tests/data/state-events.json"
        ))
        .unwrap();
        let (_, st) = call(&l, "GET", "state", "");
        let mut sent = st["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["kind"] == "recovery.replace")
            .expect("the state carries the event")
            .clone();
        sent["at"] = screen[0]["at"].clone();
        assert_eq!(sent, screen[0]);
        assert_eq!(
            key(&call(&l, "POST", "recovery/commit", &answer(true))),
            (409, Some("recovery.no_pending"))
        );

        // A code that ran out of time on a state poll: a late check says
        // so (0.2.7 test: it said "no new code is waiting").
        assert_eq!(
            call(
                &l,
                "POST",
                "recovery/create",
                r#"{"password": "right password", "replace": true}"#
            )
            .0,
            200
        );
        if let Some(p) = lock(&l.pending_recovery).as_mut() {
            p.made = Instant::now()
                .checked_sub(RECOVERY_PENDING_FOR + Duration::from_secs(1))
                .unwrap();
        }
        l.expire_pending_recovery();
        assert_eq!(STORE.load(Ordering::SeqCst), 1, "thrown away");
        assert_eq!(
            key(&call(&l, "POST", "recovery/commit", &answer(true))).1,
            Some("recovery.expired")
        );
        assert_eq!(
            key(&call(&l, "POST", "recovery/commit", &answer(true))).1,
            Some("recovery.no_pending"),
            "said once"
        );

        // The three-word check is mandatory (0.3): asking to skip it is
        // refused, with or without a waiting code, and keeps nothing.
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "recovery/commit",
                r#"{"skip_check": true}"#
            ))
            .1,
            Some("recovery.check_required")
        );
        assert_eq!(
            call(
                &l,
                "POST",
                "recovery/create",
                r#"{"password": "right password", "replace": true}"#
            )
            .0,
            200
        );
        assert_eq!(STORE.load(Ordering::SeqCst), 3, "waiting");
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "recovery/commit",
                r#"{"skip_check": true}"#
            )),
            (400, Some("recovery.check_required"))
        );
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "recovery/commit",
                r#"{"skip_check": true, "words": {}}"#
            ))
            .1,
            Some("recovery.check_required")
        );
        assert_eq!(STORE.load(Ordering::SeqCst), 3, "still waiting");
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "recovery/commit",
                r#"{"skip_check": false}"#
            ))
            .1,
            Some("request.json"),
            "no words"
        );
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "recovery/commit",
                r#"{"skip_check": true}"#
            ))
            .1,
            Some("recovery.check_required")
        );
        assert_eq!(STORE.load(Ordering::SeqCst), 3, "still pending, not kept");
        assert_eq!(call(&l, "POST", "recovery/cancel", "{}").0, 200);
        assert_eq!(STORE.load(Ordering::SeqCst), 1);
    }

    /// Encrypting an archive in place is switched off (owner 2026-12-12):
    /// a new run is refused before anything is asked or changed.
    #[test]
    fn encrypt_later_is_refused() {
        let l = live("encrypt-off");
        let b = r#"{"password": "alpha-test-password-1"}"#;
        assert_eq!(
            key(&call(&l, "POST", "archive/encrypt", b)),
            (409, Some("encrypt.off"))
        );
        assert!(lock(&l.archive_job).is_none(), "no job was started");
        // Only a run that was cut off goes on.
        assert!(encrypt_goes_on(Some("archive"), false));
        assert!(!encrypt_goes_on(Some("index"), true));
        assert!(!encrypt_goes_on(None, false));
    }

    #[test]
    fn serious_archive_needs_the_password() {
        let l = live("serious");
        let b = |extra: &str| {
            format!(r#"{{"partuuid": "x", "size_bytes": 1, "serious": true{extra}}}"#)
        };
        assert_eq!(
            key(&call(&l, "POST", "archive/create", &b(""))),
            (400, Some("request.json"))
        );
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "archive/create",
                &b(r#", "password": "wrong""#)
            )),
            (403, Some("password.wrong"))
        );
    }

    #[test]
    fn renaming_the_archive_needs_a_name_and_the_password() {
        let l = live("rename");
        let ask = |b: &str, status: u16, word: &str| {
            let r = call(&l, "POST", "archive/name", b);
            assert_eq!(key(&r), (status, Some(word)), "{b}");
        };
        for bad in [
            r#"{"password": "right"}"#.to_string(),
            r#"{"name": "  ", "password": "right"}"#.to_string(),
            r#"{"name": 5, "password": "right"}"#.to_string(),
            json!({"name": "x".repeat(41), "password": "right"}).to_string(),
        ] {
            ask(&bad, 422, "archive.name");
        }
        ask(r#"{"name": "Family"}"#, 400, "request.json");
        let wrong = r#"{"name": "Family", "password": "wrong"}"#;
        ask(wrong, 403, "password.wrong");
    }

    #[test]
    fn a_setup_request_says_what_the_archive_is_called() {
        let ask = |b: Value| new_name(&b, "archive_name");
        let long = json!({"archive_name": "x".repeat(41)});
        assert_eq!(ask(long).unwrap_err().key, "archive.name");
        assert_eq!(ask(json!({"name": 5})).unwrap(), None);
        assert_eq!(ask(json!({"archive_name": null})).unwrap(), Some(None));
        assert_eq!(
            ask(json!({"archive_name": " Family "})).unwrap(),
            Some(Some("Family".to_string()))
        );
        assert_eq!(phone_name(), "ALPArchive");
    }

    #[test]
    fn chain_joins_are_rate_limited() {
        let l = live("joinlimit");
        let bad = json!({"words": [CHAIN8.replace("ability", "abandon")]}).to_string();
        for _ in 0..5 {
            assert_eq!(
                key(&call(&l, "POST", "chain/join", &bad)),
                (400, Some("chain.checksum"))
            );
        }
        let (s, e) = call(&l, "POST", "chain/join", &bad);
        assert_eq!(s, 429);
        assert_eq!(e["error"]["key"], "chain.wait");
        assert!(e["error"]["retry_after_seconds"].as_u64().unwrap() > 0);
        // Even the right code waits.
        let good = json!({"words": [CHAIN8]}).to_string();
        assert_eq!(call(&l, "POST", "chain/join", &good).0, 429);
    }

    #[test]
    fn phone_reset_is_gone() {
        let l = live("reset-gone");
        let r = call(&l, "POST", "phone/reset", "{}");
        assert_eq!(key(&r), (410, Some("phone.reset_gone")));
    }

    #[test]
    fn phones_are_told_only_addresses_the_certificate_names() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            qr_addresses(&a(&["100.64.0.9", "192.168.1.5"])).unwrap(),
            a(&["192.168.1.5"])
        );
        let why = |v: &[&str]| qr_addresses(&a(v)).unwrap_err().message;
        assert_eq!(why(&["100.64.0.9"]), UNUSABLE_ADDRESS);
        assert!(why(&[]).contains("not on your home network"));
        let port = |wifi, a: &str| live::Port {
            name: "p".into(),
            wifi,
            carrier: true,
            address: Some(a.into()),
        };
        let (a, urls, unusable) =
            phone_addresses(&[port(false, "100.64.0.9"), port(true, "192.168.1.5")]);
        assert_eq!(a.as_deref(), Some("192.168.1.5"));
        assert_eq!((urls.len(), unusable), (1, false));
        assert_eq!(
            phone_addresses(&[port(false, "100.64.0.9")]),
            (None, vec![], true)
        );
        assert_eq!(phone_addresses(&[]), (None, vec![], false));
    }

    #[test]
    fn addresses_wired_first_with_urls() {
        let p = |name: &str, wifi: bool, a: Option<&str>| live::Port {
            name: name.into(),
            wifi,
            carrier: a.is_some(),
            address: a.map(str::to_string),
        };
        let v = addresses_json(&[
            p("wlan0", true, Some("192.168.1.40")),
            p("enp1s0", false, None),
            p("enp2s0", false, Some("10.0.0.5")),
        ]);
        assert_eq!(
            v,
            json!([
                {"address": "10.0.0.5", "url": "https://10.0.0.5", "port": "enp2s0", "kind": "wired"},
                {"address": "192.168.1.40", "url": "https://192.168.1.40", "port": "wlan0", "kind": "wifi"},
            ])
        );
        assert_eq!(addresses_json(&[]), json!([]));
    }

    #[test]
    fn the_immich_app_gets_http_only_when_allowed() {
        assert_eq!(immich_app_url("https://10.0.0.5", false), "http://10.0.0.5");
        assert_eq!(immich_app_url("https://10.0.0.5", true), "https://10.0.0.5");
        assert_eq!(immich_app_url("http://x", true), "http://x");
    }

    #[test]
    fn power_jobs_never_say_the_disk_is_stuck() {
        let mut j = Job::start(
            "power.off",
            "immich",
            "Stopping the photo service…",
            Some(10),
        );
        j.moved = Instant::now() - Duration::from_secs(STILL_WORKING + 5);
        assert_eq!(j.json()["message"], "Stopping the photo service…");
        assert_eq!(j.json()["can_cancel"], false);
    }

    #[test]
    fn check_ids_are_stable() {
        assert_eq!(check_id("Security chip (TPM)"), "tpm");
        assert_eq!(check_id("Wired network"), "wired_network");
        assert_eq!(
            check_id("AES-NI (fast encryption)"),
            "aes_ni_fast_encryption"
        );
    }

    #[test]
    fn routing_and_bodies() {
        let l = live("b");
        assert_eq!(call(&l, "GET", "nothing", "").0, 404);
        assert_eq!(call(&l, "GET", "chain/create", "").0, 405);
        let (s, e) = call(&l, "POST", "chain/create", "not json");
        assert_eq!((s, e["error"]["key"].as_str()), (400, Some("request.json")));
        let (s, e) = call(&l, "POST", "archive/create", "{}");
        assert_eq!((s, e["error"]["key"].as_str()), (400, Some("request.json")));
        let (s, st) = call(&l, "GET", "state", "");
        assert_eq!((s, st["api"].as_i64()), (200, Some(1)));
        assert_eq!(st["chain"]["state"], "none");
    }

    fn start_job(l: &Arc<Live>) -> Arc<AtomicBool> {
        let j = Job::start(
            "archive.create",
            "preparing",
            "Preparing the disk…",
            Some(0),
        );
        let c = Arc::clone(&j.cancel);
        *lock(&l.archive_job) = Some(j);
        c
    }

    /// ADR 0053: the timer's restart waits while work runs on the archive,
    /// says why, and starts no shutdown.
    #[test]
    fn the_restart_page_follows_the_arming() {
        // T-SCREEN-04 A2 reads "opens-by-itself yes" from the shutdown line
        // and relies on this page text following it.
        assert!(power_last_words(true, true, true).contains("open by itself"));
        assert!(power_last_words(true, false, true).contains("Type your ALP-OS Password"));
        assert!(!power_last_words(true, false, false).contains("open by itself"));
        assert!(!power_last_words(false, true, true).contains("open by itself"));
    }

    #[test]
    fn only_a_proven_restart_arms_and_start_over_never() {
        assert!(restart_arms(true, OpenAfter::Itself, true, false));
        assert!(!restart_arms(true, OpenAfter::Password, true, false));
        assert!(!restart_arms(false, OpenAfter::Itself, true, false));
        assert!(!restart_arms(true, OpenAfter::Itself, false, false));
        assert!(!restart_arms(true, OpenAfter::Itself, true, true));
        // Start over's restart: never, in any state.
        for (r, i, n) in [
            (true, true, false),
            (true, true, true),
            (true, false, false),
        ] {
            assert!(!restart_arms(r, RESET_RESTART, i, n));
        }
    }

    #[test]
    fn only_alpds_root_token_proves_root() {
        let with = |v: &str| Request {
            headers: vec![(reboot_schedule::ROOT_HEADER.to_string(), v.to_string())],
            ..Request::default()
        };
        let t = "0123456789abcdef";
        assert!(root_call(&with(t), Some(t)));
        assert!(!root_call(&with("0123456789abcdee"), Some(t)));
        assert!(!root_call(&with(""), Some(t)));
        assert!(!root_call(&Request::default(), Some(t)));
        // alpd made no token: nobody is root, an empty header neither.
        assert!(!root_call(&with(t), None));
        assert!(!root_call(&with(""), Some("")));
    }

    #[test]
    fn a_scheduled_restart_is_skipped_while_work_runs() {
        let l = live("scheduled-skip");
        start_job(&l);
        let (s, e) = call(&l, "POST", "power/off", r#"{"scheduled": true}"#);
        assert_eq!(
            (s, e["error"]["key"].as_str()),
            (409, Some("power.scheduled_skipped"))
        );
        assert!(
            e["error"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("archive.create")),
            "{e}"
        );
        assert!(lock(&l.power_job).is_none(), "no shutdown started");
        // A Start over in progress, and an update.
        *lock(&l.archive_job) = Some(Job::start("reset", "deleting", "Deleting…", Some(0)));
        let (_, e) = call(&l, "POST", "power/off", r#"{"scheduled": true}"#);
        assert!(
            e["error"]["message"]
                .as_str()
                .unwrap()
                .contains("Start over")
        );
        *lock(&l.archive_job) = None;
        // (Writing a version refuses every restart already: update.running.)
        lock(&l.update).job = Some(Job::start("update.check", "check", "…", None));
        let (s, e) = call(&l, "POST", "power/off", r#"{"scheduled": true}"#);
        assert_eq!(s, 409);
        assert!(e["error"]["message"].as_str().unwrap().contains("update"));
        assert!(lock(&l.power_job).is_none());
    }

    #[test]
    fn a_timer_that_fires_at_the_wrong_time_restarts_nothing() {
        let l = live("scheduled-not-due");
        lock(&l.prefs)
            .apply(&json!({"reboot_schedule":
                {"every": "once", "time": "03:00", "date": "2000-01-01"}}))
            .unwrap();
        let (s, e) = call(&l, "POST", "power/off", r#"{"scheduled": true}"#);
        assert_eq!(
            (s, e["error"]["key"].as_str()),
            (409, Some("power.scheduled_skipped")),
            "{e}"
        );
        assert!(lock(&l.power_job).is_none(), "no shutdown started");
    }

    #[test]
    fn job_progress_is_live_and_cancel_stops_it() {
        let l = live("job-cancel");
        let (s, e) = call(&l, "POST", "archive/cancel", "{}");
        assert_eq!(
            (s, e["error"]["key"].as_str()),
            (409, Some("archive.not_creating"))
        );
        let cancel = start_job(&l);
        // The step ends only once the test has asked twice.
        let (asked, twice) = std::sync::mpsc::channel::<()>();
        let me = Arc::clone(&l);
        let worker = std::thread::spawn(move || {
            let res = me.drive("archive.create", |say| {
                let mut done = 0;
                // Writes until cancelled, one update per "block".
                while !cancel.load(Ordering::Relaxed) {
                    done += 1 << 20;
                    say(&archive::checking_update(done, 8 << 30, Some(4_000_000)));
                    std::thread::sleep(Duration::from_millis(20));
                }
                let _ = twice.recv();
                Err(job::End::Cancelled)
            });
            me.finish(&res);
            res
        });
        // The API answers at once while the job works, with bytes and speed.
        // The job ends only when it is cancelled below, so an answer that
        // waited for it would never come. No limit in seconds for one
        // answer: a busy computer can stop the whole test for that long.
        let (start, mut seen) = (Instant::now(), Vec::new());
        while seen.len() < 3 {
            assert!(start.elapsed() < Duration::from_secs(60), "{seen:?}");
            let (s, st) = call(&l, "GET", "state", "");
            assert_eq!(s, 200);
            assert_eq!(st["archive"]["state"], "creating");
            let done = st["archive"]["job"]["bytes_done"].as_u64().unwrap_or(0);
            let last = seen.last().copied().unwrap_or(0);
            assert!(done >= last, "{done} after {seen:?}");
            if done > last {
                seen.push(done);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let (_, st) = call(&l, "GET", "state", "");
        let j = &st["archive"]["job"];
        assert_eq!(j["step"], "checking");
        assert_eq!(j["bytes_total"].as_u64(), Some(8 << 30));
        assert_eq!(j["bytes_per_second"].as_u64(), Some(4_000_000));
        assert!(j["seconds_left"].as_u64().is_some());
        assert!(j["message"].as_str().unwrap().contains("MB/s"));
        assert_eq!(j["can_cancel"], true);
        // Looking at disks is refused while one is written.
        let (s, e) = call(&l, "GET", "archive/candidates", "");
        assert_eq!((s, e["error"]["key"].as_str()), (409, Some("archive.busy")));
        let (s, c) = call(&l, "POST", "archive/cancel", "{}");
        assert_eq!((s, c["job"]["state"].as_str()), (202, Some("cancelling")));
        // Asking twice is fine.
        assert_eq!(call(&l, "POST", "archive/cancel", "{}").0, 202);
        asked.send(()).unwrap();
        assert_eq!(worker.join().unwrap(), Err(job::End::Cancelled));
        let (_, st) = call(&l, "GET", "state", "");
        assert_eq!(st["archive"]["job"]["state"], "cancelled");
        assert_eq!(st["archive"]["state"], "none");
        assert!(st["archive"]["error"].is_null());
    }

    #[test]
    fn a_failed_step_ends_the_job_with_a_code() {
        let l = live("job-fail");
        start_job(&l);
        let res = l.drive("archive.create", |say| {
            say(&job::Update::step("encrypting", "Encrypting…", 60));
            Err(job::End::failed(
                archive::CODE_ENCRYPT,
                "encrypting",
                "cryptsetup failed (exit status: 1): Device is busy",
            ))
        });
        l.finish(&res);
        let (_, st) = call(&l, "GET", "state", "");
        let j = &st["archive"]["job"];
        assert_eq!(j["state"], "failed");
        assert_eq!(j["can_cancel"], false);
        assert_eq!(j["error"]["key"], "archive.failed");
        assert_eq!(j["error"]["code"], archive::CODE_ENCRYPT);
        assert!(
            j["error"]["message"]
                .as_str()
                .unwrap()
                .contains("Device is busy")
        );
        let (s, e) = call(&l, "POST", "archive/cancel", "{}");
        assert_eq!(
            (s, e["error"]["key"].as_str()),
            (409, Some("archive.not_creating"))
        );
    }

    #[test]
    fn a_waiting_job_still_shows_time_passing() {
        let l = live("job-wait");
        start_job(&l);
        lock(&l.archive_job).as_mut().unwrap().moved = Instant::now() - Duration::from_secs(90);
        let (_, st) = call(&l, "GET", "state", "");
        assert!(
            st["archive"]["job"]["seconds_since_progress"]
                .as_u64()
                .unwrap()
                >= 90
        );
        // A recovery job cannot be stopped.
        lock(&l.archive_job).as_mut().unwrap().id = "archive.recover";
        let (s, e) = call(&l, "POST", "archive/cancel", "{}");
        assert_eq!((s, e["error"]["key"].as_str()), (409, Some("archive.busy")));
    }

    #[test]
    fn storage_seam_errors_map_to_api_keys() {
        assert_eq!(recovery_fail(recovery::NOT_OPEN).key, "archive.not_open");
        let gone = recovery_fail(&format!("{}WDC X", recovery::DISK_MISSING));
        assert_eq!(gone.key, "recovery.disk_missing");
        assert!(gone.message.contains("WDC X"), "{}", gone.message);
        let old = recovery_fail(recovery::OLD_ARCHIVE);
        assert_eq!(
            (status_for(old.key), old.key, old.message.as_str()),
            (409, "recovery.old_archive", recovery::OLD_ARCHIVE)
        );
        assert_eq!(recovery_fail("gocryptfs failed").key, "recovery.failed");
    }

    #[test]
    fn an_os_disk_needs_os_erase_in_the_same_request() {
        use alp_live::format::{WARN_ALPARCHIVE, WARN_SYSTEM, WARN_WINDOWS};
        let no = json!({});
        let yes = json!({"os_erase": true});
        let text = json!({"os_erase": "true"});
        assert_eq!(
            super::os_erase_allowed(&[WARN_SYSTEM], &no)
                .unwrap_err()
                .key,
            "format.os_confirm"
        );
        assert!(super::os_erase_allowed(&[WARN_WINDOWS], &text).is_err());
        assert!(super::os_erase_allowed(&[WARN_WINDOWS], &yes).is_ok());
        assert!(super::os_erase_allowed(&[WARN_ALPARCHIVE], &no).is_ok());
        assert!(super::os_erase_allowed(&[], &no).is_ok());
    }

    #[test]
    fn disk_format_checks_password_mode_and_name_and_reports_the_method() {
        static RAN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let l = Arc::new(Live {
            format: |r, say| {
                assert_eq!(r.label, "Photos");
                assert_eq!(r.fs, format::Fs::Exfat);
                say(&job::Update::step("formatting", "Making a new disk…", 88));
                RAN.fetch_add(1, Ordering::SeqCst);
                Ok("quick: signatures removed".into())
            },
            ..Arc::try_unwrap(live("format")).ok().unwrap()
        });
        // Each call brings a fresh confirmation, as after an estimate (R4).
        let body = |pw: &str, mode: &str, label: &str| {
            let c = lock(&l.confirms).issue("sdz-1", "sdz-1".into()).unwrap();
            format!(
                r#"{{"disk_id": "sdz-1", "partuuids": ["a"], "mode": "{mode}", "label": "{label}", "password": "{pw}", "confirm": "{c}"}}"#
            )
        };
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "disks/format",
                &body("wrong", "quick", "")
            )),
            (403, Some("password.wrong"))
        );
        // No confirmation, a used one, one from before a lock: refused.
        let no = r#"{"disk_id": "sdz-1", "partuuids": ["a"], "mode": "quick", "password": "right password"}"#;
        assert_eq!(
            key(&call(&l, "POST", "disks/format", no)),
            (409, Some("format.confirm_stale"))
        );
        let c = lock(&l.confirms).issue("sdz-1", "sdz-1".into()).unwrap();
        let with = |c: &str| no.replace("}", &format!(r#", "confirm": "{c}"}}"#));
        lock(&l.confirms).clear();
        assert_eq!(
            key(&call(&l, "POST", "disks/format", &with(&c))),
            (409, Some("format.confirm_stale"))
        );
        // fs: only exfat or ext4; an ext4 name may be 16 long, exFAT 11.
        let fs = |f: &str, label: &str| {
            body("right password", "quick", label)
                .replace(r#""mode""#, &format!(r#""fs": "{f}", "mode""#))
        };
        assert_eq!(
            key(&call(&l, "POST", "disks/format", &fs("ntfs", ""))),
            (400, Some("request.json"))
        );
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "disks/format",
                &fs("exfat", "Twelve chars")
            )),
            (400, Some("request.json"))
        );
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "disks/format",
                &body("right password", "fast", "")
            )),
            (400, Some("request.json"))
        );
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "disks/format",
                &body("right password", "quick", "-o x")
            )),
            (400, Some("request.json"))
        );
        assert_eq!(call(&l, "GET", "disks/format", "").0, 405);
        start_job(&l);
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "disks/format",
                &body("right password", "quick", "Photos")
            )),
            (409, Some("archive.busy"))
        );
        assert_eq!(RAN.load(Ordering::SeqCst), 0);
        *lock(&l.archive_job) = None;
        // Overwriting is only for deleting the archive (ADR 0097).
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "disks/format",
                &body("right password", "secure", "Photos")
            )),
            (400, Some("request.json"))
        );
        assert_eq!(RAN.load(Ordering::SeqCst), 0);
        // To the end: the method is in the result.
        let (s, r) = call(
            &l,
            "POST",
            "disks/format",
            &body("right password", "quick", "Photos"),
        );
        assert_eq!((s, r["job"]["id"].as_str()), (202, Some("disk.format")));
        let t = Instant::now();
        let j = loop {
            let (_, st) = call(&l, "GET", "state", "");
            let j = st["archive"]["job"].clone();
            assert_ne!(j["can_cancel"], true);
            if j["state"] != "running" || t.elapsed() > Duration::from_secs(10) {
                break j;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(j["state"], "done");
        assert_eq!(
            j["message"],
            "Done: the disk is formatted (quick: signatures removed)."
        );
        assert_eq!(RAN.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_unplugged_archive_says_what_to_do() {
        let one = disk_away_fail(&["WDC X".into()], true);
        assert_eq!(
            (one.key, one.code, one.level()),
            ("archive.disk_away", Some("ALP-STO-001"), "now")
        );
        assert_eq!(
            one.message,
            "The disk of your archive is not connected: WDC X. Your photos cannot be opened and new photos are not saved. Connect it again: the archive then opens by itself."
        );
        let two = disk_away_fail(&["A".into(), "B".into()], false).message;
        assert!(two.contains("are not connected: A and B."), "{two}");
        assert!(
            two.ends_with("Connect them again, then restart the computer."),
            "{two}"
        );
        let folder = disk_away_fail(&[], false).message;
        assert!(
            folder.starts_with("The disk of your archive is not connected. "),
            "{folder}"
        );
    }

    #[test]
    fn a_missing_pool_disk_is_named() {
        assert!(disk_missing_fail(&[], false, false, true, None).is_none());
        let back = disk_missing_fail(&[], false, true, false, None).unwrap();
        assert!(
            back.message.contains("restart the computer"),
            "{}",
            back.message
        );
        let f =
            disk_missing_fail(&["WDC WD20 X1 (2.0 TB)".into()], false, true, false, None).unwrap();
        assert_eq!(
            (f.key, f.code, f.level()),
            ("archive.disk_missing", Some("ALP-STO-001"), "now")
        );
        assert!(
            f.message
                .starts_with("A disk of your archive is missing: WDC WD20 X1 (2.0 TB)."),
            "{}",
            f.message
        );
        assert!(f.message.contains("until it is back"), "{}", f.message);
        let two = disk_missing_fail(&["A".into(), "B".into()], false, true, false, None).unwrap();
        assert!(
            two.message
                .starts_with("Disks of your archive are missing: A and B."),
            "{}",
            two.message
        );
        assert_eq!(
            list_names(&["A".into(), "B".into(), "C".into()]),
            "A, B and C"
        );
        // Connected, but not readable: named the same way, and "connect it
        // again" would be no help.
        let bad = disk_missing_fail(&["A".into(), "B".into()], true, true, false, None).unwrap();
        assert!(
            bad.message
                .starts_with("Disks of your archive cannot be read: ")
        );
        assert!(bad.message.contains("the disks are broken"));
        let bad = disk_missing_fail(&["WDC X".into()], true, true, false, None).unwrap();
        assert_eq!((bad.key, bad.code), (f.key, f.code));
        assert!(
            bad.message
                .starts_with("A disk of your archive cannot be read: WDC X.")
                && bad.message.contains("not saved")
                && !bad.message.contains("Connect it"),
            "{}",
            bad.message
        );
        // It reaches the home screen as an alert.
        let st = json!({"archive": {"error": fail_json(&f)}});
        assert_eq!(alerts(&st, None)[0]["code"], "ALP-STO-001");
        assert!(look_only_fail(&[], false).is_none());
        let f = look_only_fail(&[], true).unwrap();
        assert_eq!(f.key, "archive.look_only");
        // The disk that is left is not connected: that comes first.
        assert!(look_only_fail(&["A".into()], true).is_none());
    }

    /// A mirror goes on saving with one disk, so the alert never says that
    /// photos are not saved, and it stays until the copy is repaired.
    #[test]
    fn a_dropped_mirror_disk_is_an_alert_until_repaired() {
        let gone = ["WDC X".to_string()];
        let say = |missing: &[String], degraded, saving, repair| {
            let f = disk_missing_fail(missing, false, degraded, saving, repair).unwrap();
            assert_eq!(f.code, Some("ALP-STO-001"));
            f.message
        };
        let out = say(&gone, false, true, Some(Repair::Needed));
        assert!(
            out.contains("WDC X") && out.contains("still saved"),
            "{out}"
        );
        assert!(!out.contains("not saved"), "{out}");
        // Also in the seconds before the drop is noted.
        assert_eq!(say(&gone, false, true, None), out);
        let back = say(&[], false, true, Some(Repair::Needed));
        assert!(back.contains("Restart the computer"), "{back}");
        let runs = say(&[], false, true, Some(Repair::Running));
        assert!(
            runs.contains("being repaired") && !runs.contains("estart"),
            "{runs}"
        );
        let failed = say(&[], false, true, Some(Repair::Failed));
        assert!(failed.contains("could not be repaired"), "{failed}");
        // Started without the disk, or an archive on one disk: not saved.
        let old = say(&gone, true, false, Some(Repair::Needed));
        assert!(
            old.contains("not saved") && old.contains("newest photos"),
            "{old}"
        );
        assert!(say(&gone, false, false, None).contains("not saved"));
    }

    #[test]
    fn the_first_setup_step_is_the_place() {
        let stick = json!(true);
        let disk = json!(false);
        let st = |d: &Value, pool: &str, job: Value| {
            json!({"hardware": {"on_stick": d}, "pool": pool, "lock": {"state": "setup"},
                   "install": {"available": true, "job": job}})
        };
        assert_eq!(setup_place(&st(&stick, "none", Value::Null)), "choose");
        assert_eq!(setup_place(&st(&disk, "none", Value::Null)), "done");
        assert_eq!(setup_place(&st(&stick, "waiting", Value::Null)), "done");
        let ok = json!({"running": false, "result": "ok"});
        // Setup v3 (ADR 0034): installed, the archive is prepared next,
        // still from the stick; "Restart" only once that is closed.
        assert_eq!(setup_place(&st(&stick, "none", ok.clone())), "preparing");
        let mut closed = st(&stick, "none", ok.clone());
        closed["install"]["target"] = json!({"state": "done"});
        assert_eq!(setup_place(&closed), "installed");
        closed["install"]["target"] = json!({"state": "words"});
        assert_eq!(setup_place(&closed), "preparing");
        let mut adv_done = st(&stick, "none", ok.clone());
        adv_done["lock"]["state"] = "open".into();
        assert_eq!(setup_place(&adv_done), "installed", "Settings > Advanced");
        assert_eq!(
            setup_place(&st(&stick, "waiting", ok)),
            "done",
            "kept on the stick"
        );
        let failed = json!({"running": false, "result": "ALP-INST-405"});
        assert_eq!(setup_place(&st(&stick, "none", failed)), "choose");
        // The installer runs from the setup (no password on the stick):
        // the loading page.
        let running = json!({"running": true});
        assert_eq!(
            setup_place(&st(&stick, "none", running.clone())),
            "preparing"
        );
        let mut adv = st(&stick, "none", running);
        adv["lock"]["state"] = "open".into();
        assert_eq!(setup_place(&adv), "done", "Settings > Advanced");
        // Kept on the stick without a disk (owner 2026-11-29): the
        // password was set there, so the place is settled; the archive's
        // place is asked next.
        let mut kept = st(&stick, "none", Value::Null);
        kept["lock"]["state"] = "open".into();
        assert_eq!(setup_place(&kept), "done");
        kept["lock"]["state"] = "locked".into();
        assert_eq!(setup_place(&kept), "done");
        // Hardware not checked yet: never guess.
        let pending = json!({"pool": "none", "install": {"available": true}});
        assert_eq!(setup_place(&pending), "done");
        // Only a set password settles the stick: an unknown or missing
        // lock state still asks.
        kept["lock"]["state"] = "odd".into();
        assert_eq!(setup_place(&kept), "choose");
        kept["lock"] = Value::Null;
        assert_eq!(setup_place(&kept), "choose");
    }

    #[test]
    fn archive_encrypted_follows_the_record_then_the_format() {
        use archive::Format;
        let never = || panic!("the level is not asked when a record says it");
        assert!(!archive_encrypted(
            Some(false),
            Some(Format::Gocryptfs),
            never
        ));
        assert!(archive_encrypted(Some(true), None, never));
        assert!(!archive_encrypted(None, Some(Format::Plain), never));
        assert!(archive_encrypted(None, Some(Format::Gocryptfs), never));
        assert!(archive_encrypted(None, Some(Format::Luks), never));
        // Live archive made encrypted, level changed later: the folder
        // still is what it is.
        assert!(archive_encrypted(None, Some(Format::Gocryptfs), || true));
        assert!(!archive_encrypted(None, None, || true));
        assert!(archive_encrypted(None, None, || false));
    }

    #[test]
    fn a_whole_disk_without_encryption_is_allowed_on_the_stick() {
        // Owner 2026-12-12: encryption is never forced by the whole disk.
        assert!(create_pool_refusal(Some(true), false, false).is_none());
        assert!(create_pool_refusal(Some(true), false, true).is_none());
        // Encrypted, or an installed disk: allowed.
        assert!(create_pool_refusal(Some(true), true, false).is_none());
        assert!(create_pool_refusal(Some(false), false, false).is_none());
        // Not known yet: never guessed.
        assert_eq!(
            create_pool_refusal(None, false, false).unwrap().key,
            "archive.not_ready"
        );
        assert!(create_pool_refusal(None, true, false).is_none());
    }

    #[test]
    fn the_hottest_sensor_in_degrees() {
        let t = std::env::temp_dir().join(format!("alp-temp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        for (f, v) in [
            ("class/hwmon/hwmon0/temp1_input", "45500"),
            ("class/hwmon/hwmon0/temp2_input", "-1000"),
            ("class/hwmon/hwmon1/temp1_input", "255000"),
            ("class/thermal/thermal_zone0/temp", "51000"),
            ("class/hwmon/hwmon0/fan1_input", "90000"),
        ] {
            let p = t.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, v).unwrap();
        }
        assert_eq!(temperature_c(&t), Some(51));
        assert_eq!(temperature_c(&t.join("none")), None);
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn a_full_archive_says_so_and_the_gallery_goes_on() {
        let up = json!({"state": "ready", "error": null});
        assert_eq!(with_room(up.clone(), Room::Enough), up);
        // Deleting needs the photo service, so it is not called paused.
        let v = with_room(up.clone(), Room::NoUploads);
        assert_eq!(v["state"], "ready");
        assert_eq!(v["error"]["key"], "space.full");
        assert_eq!(with_room(up, Room::Stopped)["state"], "paused");
        // Its own fault is not hidden behind the full disk.
        let bad = json!({"state": "failed", "error": {"key": "immich.failed"}});
        assert_eq!(with_room(bad.clone(), Room::NoUploads), bad);
    }

    #[test]
    fn a_start_stick_left_in_is_an_alert() {
        let st = json!({"hardware": {"root_elsewhere": true}});
        let a = alerts(&st, None);
        assert_eq!(a[0]["code"], "ALP-BOOT-002");
        // The system runs from the stick: pulling it now would stop it.
        let said = a[0]["message"].as_str().unwrap();
        assert!(said.find("Shut down").unwrap() < said.find("take out").unwrap());
        assert!(alerts(&json!({"hardware": {"root_elsewhere": false}}), None).is_empty());
    }

    #[test]
    fn alerts_and_the_worst_status() {
        let ok = json!({"index": {"space": "ok"}, "archive": {"space": "ok", "error": null}, "immich": {}});
        assert!(alerts(&ok, None).is_empty());
        assert_eq!(status_of(&alerts(&ok, Some("healthy")))["level"], "ok");
        let st = json!({"index": {"space": "low"}, "archive": {"space": "full",
            "error": {"key": "archive.missing", "level": "now", "message": "m", "code": "ALP-STO-001"}},
            "immich": {"error": fail_json(&Fail::new("space.full", "full"))}});
        let a = alerts(&st, Some("wear"));
        let keys: Vec<&str> = a.iter().map(|x| x["key"].as_str().unwrap()).collect();
        assert_eq!(
            keys,
            [
                "index.space_low",
                "archive.space_full",
                "archive.missing",
                "space.full",
                "archive.disk_wear"
            ]
        );
        assert_eq!(status_of(&a)["level"], "now");
        // Wear alone is "action needed" (spec block 10 disk mapping).
        let a = alerts(&json!({}), Some("wear"));
        assert_eq!(status_of(&a)["level"], "action");
        // A failing archive disk (alpd's own SMART check) is critical.
        let a = alerts(&st, Some("failing"));
        let s = status_of(&a);
        assert_eq!(
            (s["level"].as_str(), s["code"].as_str()),
            (Some("critical"), Some("ALP-STO-117"))
        );
        // Too hot: red, but uploads go on (only critical stops them).
        let s = status_of(&alerts(&json!({"system": {"too_hot": true}}), None));
        assert_eq!(
            (s["level"].as_str(), s["code"].as_str()),
            (Some("now"), Some("ALP-HW-110"))
        );
        assert!(alerts(&json!({"system": {"too_hot": false}}), None).is_empty());
        // Damage without a good copy; repaired places are no alert.
        let a = alerts(
            &json!({"archive": {"check": {"repaired": 4, "lost": 0}}}),
            None,
        );
        assert!(a.is_empty());
        let a = alerts(
            &json!({"archive": {"check": {"repaired": 4, "lost": 1}, "safety": {"repairs": true}}}),
            None,
        );
        assert_eq!(
            (a[0]["level"].as_str(), a[0]["code"].as_str()),
            (Some("now"), Some("ALP-STO-127"))
        );
        // One copy: it says that nothing can repair it, and what would.
        let one = alerts(
            &json!({"archive": {"check": {"lost": 1}, "safety": {"disks": "one_disk", "repairs": false}}}),
            None,
        );
        assert!(one[0]["message"].as_str().unwrap().contains("two disks"));
        assert!(!a[0]["message"].as_str().unwrap().contains("two disks"));
        // Every error answer carries its level.
        assert_eq!(
            fail_json(&Fail::new("password.wrong", "x"))["level"],
            "note"
        );
    }

    #[test]
    fn the_running_work_is_listed_for_a_signed_in_screen_only() {
        let l = live("work");
        let j = Job::start("disk.format", "erasing", "Erasing FAMILY DISK…", Some(30));
        *lock(&l.archive_job) = Some(j.clone());
        let line = |v: &Value| {
            v["work"]
                .as_array()
                .unwrap()
                .iter()
                .find(|w| w["kind"] == "prepare_disk")
                .cloned()
        };
        let v = l.state(true);
        let w = line(&v).unwrap();
        assert_eq!(
            (&w["state"], &w["percent"]),
            (&json!("running"), &json!(30))
        );
        // The job's own answer is as before; its words are not in the list.
        assert_eq!(v["archive"]["job"]["message"], "Erasing FAMILY DISK…");
        assert!(!v["work"].to_string().contains("FAMILY"));
        // The end shows only if the panel saw the work before. The panel is
        // one for all tests: another one that looks in between, with no such
        // work, makes it forget, so once more.
        let mut ended = j.clone();
        ended.state = "done";
        let told = (0..200).any(|_| {
            *lock(&l.archive_job) = Some(j.clone());
            assert_eq!(line(&l.state(true)).unwrap()["state"], "running");
            *lock(&l.archive_job) = Some(ended.clone());
            line(&l.state(true)).is_some_and(|w| w["state"] == "done")
        });
        assert!(told);
        // Locked: not even that something runs.
        assert_eq!(l.state(false).get("work"), Some(&Value::Null));
    }

    #[test]
    fn disk_check_runs_as_a_job_and_is_logged() {
        let l = Arc::new(Live {
            check: |id, _, say| {
                assert_eq!(id, "sdy-3");
                say(&job::Update::step("checking", "Checking sdy1…", 50));
                Ok("sdy1 (EXFAT): no problems found.".into())
            },
            ..Arc::try_unwrap(live("check")).ok().unwrap()
        });
        assert_eq!(
            key(&call(&l, "POST", "disks/check", "{}")),
            (400, Some("request.json"))
        );
        assert_eq!(call(&l, "GET", "disks/check", "").0, 405);
        let (s, r) = call(&l, "POST", "disks/check", r#"{"disk_id": "sdy-3"}"#);
        assert_eq!((s, r["job"]["id"].as_str()), (202, Some("disk.check")));
        let t = Instant::now();
        let j = loop {
            let (_, st) = call(&l, "GET", "state", "");
            let j = st["archive"]["job"].clone();
            if j["state"] != "running" || t.elapsed() > Duration::from_secs(10) {
                break j;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(j["state"], "done");
        assert_eq!(j["message"], "sdy1 (EXFAT): no problems found.");
        let (_, ev) = call(&l, "GET", "events", "");
        let mine: Vec<&Value> = ev["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "disk.check")
            .collect();
        assert_eq!(
            mine.iter()
                .map(|e| e["result"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["started", "done"]
        );
        // Eject: a request without a disk is refused; in tests nothing is switched off.
        assert_eq!(
            key(&call(&l, "POST", "disks/eject", "{}")),
            (400, Some("request.json"))
        );
        assert_eq!(
            call(&l, "POST", "disks/eject", r#"{"disk_id": "sdy-3"}"#).0,
            200
        );
        assert_eq!(status_for("disk.open"), 409);
    }

    #[test]
    fn a_disk_is_renamed_only_with_the_password() {
        let l = live("rename");
        let ask = |pw: &str, name: &str| {
            json!({"disk_id": "sdy-3", "partuuids": ["p1"], "partuuid": "p1",
                   "name": name, "password": pw})
            .to_string()
        };
        assert_eq!(
            key(&call(&l, "POST", "disks/rename", "{}")),
            (400, Some("request.json"))
        );
        assert_eq!(
            key(&call(&l, "POST", "disks/rename", &ask("wrong", "Holiday"))),
            (403, Some("password.wrong"))
        );
        let pw = "right password";
        for bad in ["", "-L", "a;b", &"x".repeat(33)] {
            assert_eq!(
                key(&call(&l, "POST", "disks/rename", &ask(pw, bad))),
                (422, Some("disk.rename_name")),
                "{bad}"
            );
        }
        assert_eq!(call(&l, "POST", "disks/rename", &ask(pw, "Holiday")).0, 200);
        assert_eq!(call(&l, "GET", "disks/rename", "").0, 405);
        assert!(!free_route("disks/rename"));
        // The slot is free again, and the name is in no event.
        assert!(!Job::running(&lock(&l.archive_job)));
        *lock(&l.archive_job) = Some(Job::start("disk.check", "checking", "x", None));
        assert_eq!(
            key(&call(&l, "POST", "disks/rename", &ask(pw, "Holiday"))),
            (409, Some("archive.busy"))
        );
    }

    #[test]
    fn disk_prepare_checks_password_and_disk() {
        let l = live("prepare");
        let body = |pw: &str, id: &str| {
            format!(r#"{{"disk_id": "{id}", "partuuids": ["a"], "password": "{pw}"}}"#)
        };
        assert_eq!(
            key(&call(&l, "POST", "disks/prepare", &body("wrong", "sdz-1"))),
            (403, Some("password.wrong"))
        );
        // Not a disk id at all: never looked up, never erased.
        if archive::record().is_none() {
            assert_eq!(
                key(&call(
                    &l,
                    "POST",
                    "disks/prepare",
                    &body("right password", "../sda")
                )),
                (404, Some("disk.not_found"))
            );
        }
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "disks/prepare",
                r#"{"disk_id": "sdz-1"}"#
            )),
            (400, Some("request.json"))
        );
        assert_eq!(call(&l, "GET", "disks/prepare", "").0, 405);
        assert_eq!(status_for("disk.changed"), 409);
        assert_eq!(status_for("disk.refused"), 422);
        // While a disk is prepared the archive is still "none".
        let mut j = Job::start("disk.prepare", "erasing", "Erasing the disk…", Some(30));
        j.state = "running";
        *lock(&l.archive_job) = Some(j);
        let (_, st) = call(&l, "GET", "state", "");
        assert_eq!(st["archive"]["job"]["id"], "disk.prepare");
        assert_eq!(st["archive"]["state"], "none");
        assert_eq!(st["archive"]["job"]["can_cancel"], false);
        let (s, e) = call(&l, "POST", "archive/cancel", "{}");
        assert_eq!((s, e["error"]["key"].as_str()), (409, Some("archive.busy")));
    }

    /// Start over runs only from the stick (owner's decision, 0.2.89).
    fn from_stick(l: &Arc<Live>) {
        lock(&l.hardware)["on_stick"] = true.into();
    }

    /// The body of `POST reset` as the clients send it: the password and
    /// the single-use token from `reset/confirm`.
    fn reset_body(l: &Arc<Live>) -> String {
        let (_, r) = call(
            l,
            "POST",
            "reset/confirm",
            r#"{"password": "right password"}"#,
        );
        format!(
            r#"{{"password": "right password", "confirm": "{}"}}"#,
            r["confirm"].as_str().unwrap_or("")
        )
    }

    #[test]
    fn reset_needs_the_password_and_backs_off() {
        static WIPED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let l = live("reset");
        // Not known to run from the stick (an installed computer): refused
        // before anything else, nothing deleted.
        for path in ["reset/confirm", "reset"] {
            let (s, e) = call(&l, "POST", path, r#"{"password": "right password"}"#);
            assert_eq!(
                (s, e["error"]["key"].as_str()),
                (409, Some("reset.installed"))
            );
        }
        from_stick(&l);
        // No password, a wrong one, or a busy job: nothing is deleted
        // (`wipe` panics in this test unless replaced below).
        let (s, e) = call(&l, "POST", "reset", "{}");
        assert_eq!((s, e["error"]["key"].as_str()), (400, Some("request.json")));
        let (s, e) = call(&l, "POST", "reset", r#"{"password": "guess"}"#);
        assert_eq!(
            (s, e["error"]["key"].as_str()),
            (403, Some("password.wrong"))
        );
        let l = Arc::new(Live {
            wipe: |_, _, say| {
                say(&job::Update::step("erasing", "Erasing the stick… 50%", 55));
                WIPED.fetch_add(1, Ordering::SeqCst);
                Ok("the archive file was deleted".into())
            },
            ..Arc::try_unwrap(live("reset2")).ok().unwrap()
        });
        from_stick(&l);
        start_job(&l);
        let body = reset_body(&l);
        let (s, e) = call(&l, "POST", "reset", &body);
        assert_eq!((s, e["error"]["key"].as_str()), (409, Some("archive.busy")));
        assert_eq!(WIPED.load(Ordering::SeqCst), 0);
        *lock(&l.archive_job) = None;
        lock(&l.prefs).idle_lock_seconds = 42;
        let body = reset_body(&l);
        let (s, r) = call(&l, "POST", "reset", &body);
        assert_eq!((s, r["job"]["id"].as_str()), (202, Some("reset")));
        // A job now (the wipe of an unprotected stick takes minutes).
        let t = Instant::now();
        while lock(&l.archive_job)
            .as_ref()
            .is_some_and(|j| j.state == "running")
            && t.elapsed() < Duration::from_secs(10)
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        {
            let g = lock(&l.archive_job);
            let j = g.as_ref().unwrap();
            assert_eq!(j.state, "done");
            assert_eq!(j.message, "Done: the archive file was deleted.");
        }
        assert_eq!(WIPED.load(Ordering::SeqCst), 1);
        // The old preferences in memory go with the file (nothing writes
        // them back before the restart).
        assert_eq!(*lock(&l.prefs), prefs::Prefs::default());
        // Not a real system (tests): no restart. With one, the job would
        // have stayed `running` through the pause and said so.
        assert!(lock(&l.power_job).is_none());
        // Wrong passwords: after five, wait (shared with sign-in and check).
        for _ in 0..5 {
            assert_eq!(
                call(&l, "POST", "password/check", r#"{"password": "nope"}"#).0,
                403
            );
        }
        let body = reset_body(&l);
        let (s, e) = call(&l, "POST", "reset", &body);
        assert_eq!(
            (s, e["error"]["key"].as_str()),
            (429, Some("password.wait"))
        );
        assert!(e["error"]["retry_after_seconds"].as_u64().unwrap() > 0);
        assert_eq!(WIPED.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_computer_restarts_only_after_everything_was_deleted() {
        // Owner's 0.2.89 report: "Start over" did not restart, and the next
        // start was not a first start.
        assert!(restart_after_reset(&Ok(()), true));
        // A failure stays on the screen with its reason (Try again).
        let failed = Err(job::End::failed(archive::CODE_RESET, "erasing", "no"));
        assert!(!restart_after_reset(&failed, true));
        assert!(!restart_after_reset(&Err(job::End::Cancelled), true));
        // Never in the tests (`require_index` off).
        assert!(!restart_after_reset(&Ok(()), false));
        // The finished reset stays readable for a moment, but not long.
        assert!((3..=15).contains(&RESET_RESTART_PAUSE.as_secs()));
    }

    #[test]
    fn a_reset_never_ends_with_a_password_that_opens_nothing() {
        let done = |r: Result<String, Fail>| r.unwrap();
        let fail = |r: Result<String, Fail>| r.unwrap_err().message;
        // Everything erased: the method goes into the result.
        assert_eq!(
            done(reset_outcome(
                "the archive was deleted",
                false,
                Ok("wiped".into()),
                true,
                Some(Ok(()))
            )),
            "the archive was deleted; the stick: wiped"
        );
        // Nothing erased on the stick (its config still names it): the
        // password still works, so trying again works.
        let m = fail(reset_outcome("x", false, Err("busy".into()), false, None));
        assert!(m.contains("busy") && m.contains("please try again"), "{m}");
        // Review N3: a pool's photo disks were erased before the stick
        // failed; the message says so, not only "nothing more".
        let m = fail(reset_outcome(
            "WDC (500 GB) was erased and is now an empty exFAT disk",
            true,
            Err("busy".into()),
            false,
            None,
        ));
        assert!(
            m.contains("Already done: WDC (500 GB) was erased") && m.contains("try again"),
            "{m}"
        );
        // The config is gone but the erase stopped part-way: the stick is at
        // setup, which finishes the erase. Done (and the restart follows),
        // never "try again" (the password cannot be checked any more).
        let m = done(reset_outcome(
            "x",
            false,
            Err("cut".into()),
            true,
            Some(Ok(())),
        ));
        assert!(
            m.contains("cut") && m.contains("next setup finishes"),
            "{m}"
        );
        // A file of the old setup that stays (a read-only stick): failed,
        // and it says how to go on, not "try again".
        let m = fail(reset_outcome(
            "x",
            false,
            Ok("wiped".into()),
            true,
            Some(Err("admin.pwd: EROFS".into())),
        ));
        assert!(m.contains("admin.pwd") && !m.contains("try again"), "{m}");
    }

    #[test]
    fn start_over_runs_only_from_the_stick() {
        // Owner's decision (0.2.89, option A): an installed computer, or one
        // not known to run from the stick, is refused. Reinstalling is no
        // advice: the installer refuses a disk that holds ALP-OS.
        assert!(reset_allowed(Some(true)).is_ok());
        for on_stick in [Some(false), None] {
            let f = reset_allowed(on_stick).unwrap_err();
            assert_eq!((f.key, status_for(f.key)), ("reset.installed", 409));
            assert!(
                f.message.contains("Nothing was deleted") && !f.message.contains("reinstall"),
                "{}",
                f.message
            );
        }
    }

    #[test]
    fn start_over_keeps_the_archive_unless_asked() {
        // Owner decision 2026-12-21: erase only with the person's "yes";
        // an older client without the field keeps the archive.
        let req = |b: &str| Request {
            method: "POST".into(),
            path: format!("{PREFIX}reset"),
            body: b.as_bytes().to_vec().into(),
            ..Request::default()
        };
        for b in [
            r#"{"password":"x"}"#,
            r#"{"password":"x","erase_archive":false}"#,
            r#"{"password":"x","erase_archive":"yes"}"#,
            r#"{"password":"x","erase_disks":false}"#,
            // Review N1: an explicit "no" wins over the older name.
            r#"{"password":"x","erase_archive":false,"erase_disks":true}"#,
            "not json",
        ] {
            assert!(!erase_archive_ok(&req(b)), "{b}");
        }
        for b in [
            r#"{"password":"x","erase_archive":true}"#,
            r#"{"password":"x","erase_disks":true}"#,
        ] {
            assert!(erase_archive_ok(&req(b)), "{b}");
        }
    }

    #[test]
    fn a_kept_archive_must_open_again_without_this_stick() {
        use archive::KeepCheck::{Never, NoArchive, Opens, Unknown};
        // Nothing recorded, or every kept archive opens: allowed.
        for (p, f) in [
            (NoArchive, NoArchive),
            (Opens, NoArchive),
            (NoArchive, Opens),
            (Opens, Opens),
        ] {
            assert!(keep_refusal(p, f).is_ok(), "{p:?} {f:?}");
        }
        // An encrypted pool or folder without its own way back in: refused.
        for (p, f) in [
            (Never, NoArchive),
            (NoArchive, Never),
            (Never, Opens),
            (Never, Unknown),
        ] {
            let e = keep_refusal(p, f).unwrap_err();
            assert_eq!((e.key, status_for(e.key)), ("reset.keep_unopenable", 409));
            assert!(e.message.contains("Nothing was deleted"), "{}", e.message);
        }
        // Review B1: encrypted but not looked at (disks unplugged): refused,
        // never allowed, since the stick held the only key it knows of.
        for (p, f) in [(Unknown, NoArchive), (NoArchive, Unknown), (Opens, Unknown)] {
            let e = keep_refusal(p, f).unwrap_err();
            assert_eq!((e.key, status_for(e.key)), ("reset.keep_unknown", 409));
            assert!(
                e.message.contains("Connect your photo disks first"),
                "{}",
                e.message
            );
            assert!(e.message.contains("Nothing was deleted"), "{}", e.message);
        }
    }

    #[test]
    fn a_keep_token_never_erases_and_an_erase_token_names_its_disks() {
        let plan = vec![pool::MemberAt::Erase {
            name: "WDC (500 GB)".into(),
            disk: "sdb".into(),
            disk_id: "wwn-1-7".into(),
            shown: vec!["AA".into()],
        }];
        let keep = reset_binding(false, None);
        assert_eq!(keep, reset_binding(false, Some(&plan)));
        assert_ne!(keep, reset_binding(true, None));
        assert_ne!(keep, reset_binding(true, Some(&plan)));
        assert_eq!(reset_binding(true, Some(&plan)), pool::plan_binding(&plan));
        assert_eq!(reset_binding(true, None), RESET_CONFIRM_ID);
    }

    #[test]
    fn an_install_and_an_update_never_run_together() {
        let l = live("install-or-update");
        let start =
            |l: &Arc<Live>| call(l, "POST", "install/start", "{}").1["error"]["key"].clone();
        lock(&l.update).claim(false, "update.check", "…").unwrap();
        assert_eq!(start(&l), "update.busy");
        // The check ended: the install is looked at (this one names no disk).
        lock(&l.update).job = None;
        assert_eq!(start(&l), "request.invalid");
        let e = lock(&l.update)
            .claim(true, "update.apply", "…")
            .unwrap_err();
        assert_eq!(e.key, "install.busy");
        assert!(lock(&l.update).job.is_none());
    }

    #[test]
    fn nothing_new_starts_while_a_reset_erases_or_restarts() {
        let l = live("resetting");
        let busy = |l: &Arc<Live>| {
            for (path, body) in [
                ("password/setup", r#"{"password":"a new password 1"}"#),
                ("install/start", "{}"),
            ] {
                let (s, e) = call(l, "POST", path, body);
                assert_eq!(
                    (s, e["error"]["key"].as_str()),
                    (409, Some("reset.running")),
                    "{path}"
                );
            }
        };
        *lock(&l.archive_job) = Some(Job::start(
            "reset",
            "erasing",
            "Erasing the stick…",
            Some(40),
        ));
        busy(&l);
        // No archive is being made meanwhile (review round 2).
        assert_eq!(l.archive_state()["state"], "none");
        // The restart after it.
        *lock(&l.archive_job) = None;
        *lock(&l.power_job) = Some(Job::start("power.restart", "immich", "…", Some(10)));
        busy(&l);
        // A failed reset holds nothing up.
        *lock(&l.power_job) = None;
        let mut j = Job::start("reset", "erasing", "…", Some(40));
        j.state = "failed";
        *lock(&l.archive_job) = Some(j);
        assert!(!l.resetting());
    }

    #[test]
    fn the_photo_service_never_starts_by_itself_during_a_job() {
        let l = live("photos-start-idle");
        assert!(l.photos_may_start(&None));
        // Start over and encrypting stopped it to close the disks: every
        // job in the slot keeps it down until the job itself starts it.
        for id in ["reset", "archive.encrypt", "archive.create"] {
            let mut j = Job::start(id, "deleting", "…", Some(3));
            assert!(!l.photos_may_start(&Some(j.clone())), "{id}");
            j.state = "failed";
            assert!(l.photos_may_start(&Some(j)), "{id} is over");
        }
        *lock(&l.power_job) = Some(Job::start("power.restart", "immich", "…", Some(10)));
        assert!(!l.photos_may_start(&None));
    }

    #[test]
    fn reset_with_confirm_needs_the_single_use_token() {
        let inner = Arc::try_unwrap(live("reset-confirm")).ok().unwrap();
        let l = Arc::new(Live {
            require_reset_confirm: true,
            wipe: |_, _, _| Ok("deleted".into()),
            ..inner
        });
        from_stick(&l);
        let pw = r#"{"password": "right password"}"#;
        // No token, or a made-up one: refused, nothing erased, job slot free.
        let (s, e) = call(&l, "POST", "reset", pw);
        assert_eq!(
            (s, e["error"]["key"].as_str()),
            (400, Some("reset.confirm"))
        );
        let (s, e) = call(
            &l,
            "POST",
            "reset",
            r#"{"password": "right password", "confirm": "00000000000000000000000000000001"}"#,
        );
        assert_eq!(
            (s, e["error"]["key"].as_str()),
            (400, Some("reset.confirm"))
        );
        // The token needs the password too.
        let (s, _) = call(&l, "POST", "reset/confirm", r#"{"password": "guess"}"#);
        assert_eq!(s, 403);
        let (s, r) = call(&l, "POST", "reset/confirm", pw);
        assert_eq!(s, 200);
        // No pool here: no photo disk to name (review S4).
        assert_eq!((&r["erases"], &r["missing"]), (&json!([]), &json!([])));
        let token = r["confirm"].as_str().unwrap().to_string();
        // A wrong password with a good token still refuses (and the token
        // is not used up by a request that failed before it).
        let body_ok = format!(r#"{{"password": "right password", "confirm": "{token}"}}"#);
        let body_bad = format!(r#"{{"password": "guess", "confirm": "{token}"}}"#);
        assert_eq!(call(&l, "POST", "reset", &body_bad).0, 403);
        assert_eq!(call(&l, "POST", "reset", &body_ok).0, 202);
        let t = Instant::now();
        while lock(&l.archive_job)
            .as_ref()
            .is_some_and(|j| j.state == "running")
            && t.elapsed() < Duration::from_secs(10)
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        // Single use: the same token cannot wipe again.
        let (s, e) = call(&l, "POST", "reset", &body_ok);
        assert_eq!(
            (s, e["error"]["key"].as_str()),
            (400, Some("reset.confirm"))
        );
    }

    #[test]
    fn the_reset_job_erases_only_what_the_last_warning_said() {
        // Owner decision 2026-12-21: keep (the default) and erase each have
        // their own token; the job is told which one was confirmed.
        static ERASE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(9);
        let inner = Arc::try_unwrap(live("reset-keep")).ok().unwrap();
        let l = Arc::new(Live {
            require_reset_confirm: true,
            wipe: |bound, way, _| {
                assert!(bound.is_none(), "no pool here");
                let said = match way {
                    None => 0,
                    Some(WipeMode::Quick) => 1,
                    Some(WipeMode::Secure) => 2,
                };
                ERASE.store(said, Ordering::SeqCst);
                Ok("done".into())
            },
            ..inner
        });
        from_stick(&l);
        let wait = |l: &Arc<Live>| {
            let t = Instant::now();
            while lock(&l.archive_job)
                .as_ref()
                .is_some_and(|j| j.state == "running")
                && t.elapsed() < Duration::from_secs(10)
            {
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let token = |l: &Arc<Live>, body: &str| {
            let (s, r) = call(l, "POST", "reset/confirm", body);
            assert_eq!(s, 200, "{r}");
            r["confirm"].as_str().unwrap().to_string()
        };
        // A keep token (no field: an older client) cannot erase.
        let keep = token(&l, r#"{"password": "right password"}"#);
        let (s, e) = call(
            &l,
            "POST",
            "reset",
            &format!(
                r#"{{"password": "right password", "confirm": "{keep}", "erase_archive": true}}"#
            ),
        );
        assert_eq!(
            (s, e["error"]["key"].as_str()),
            (400, Some("reset.confirm"))
        );
        assert_eq!(ERASE.load(Ordering::SeqCst), 9, "nothing ran");
        // An erase token cannot keep (the person saw the erase warning).
        let erase = token(
            &l,
            r#"{"password": "right password", "erase_archive": true}"#,
        );
        let (s, e) = call(
            &l,
            "POST",
            "reset",
            &format!(r#"{{"password": "right password", "confirm": "{erase}"}}"#),
        );
        assert_eq!(
            (s, e["error"]["key"].as_str()),
            (400, Some("reset.confirm"))
        );
        assert_eq!(ERASE.load(Ordering::SeqCst), 9, "nothing ran");
        // Keep: confirmed and run as a keep.
        let keep = token(
            &l,
            r#"{"password": "right password", "erase_archive": false}"#,
        );
        let (s, _) = call(
            &l,
            "POST",
            "reset",
            &format!(r#"{{"password": "right password", "confirm": "{keep}"}}"#),
        );
        assert_eq!(s, 202);
        wait(&l);
        assert_eq!(ERASE.load(Ordering::SeqCst), 0, "kept");
        // Erase: confirmed and run as an erase.
        let (s, r) = call(
            &l,
            "POST",
            "reset/confirm",
            r#"{"password": "right password", "erase_archive": true}"#,
        );
        assert_eq!((s, &r["erase_archive"]), (200, &json!(true)));
        let erase = r["confirm"].as_str().unwrap().to_string();
        *lock(&l.archive_job) = None;
        let (s, _) = call(
            &l,
            "POST",
            "reset",
            &format!(
                r#"{{"password": "right password", "confirm": "{erase}", "erase_archive": true, "way": "safe"}}"#
            ),
        );
        assert_eq!(s, 202);
        wait(&l);
        assert_eq!(ERASE.load(Ordering::SeqCst), 2, "written over");
    }

    #[test]
    fn only_an_erased_archive_can_be_written_over() {
        // ADR 0097: quick when nothing is said, safe only with an erase.
        let way = |b: Value, erase| super::erase_way(&b, erase);
        assert_eq!(way(json!({}), true).unwrap(), Some(WipeMode::Quick));
        assert_eq!(
            way(json!({"way": "quick"}), true).unwrap(),
            Some(WipeMode::Quick)
        );
        assert_eq!(
            way(json!({"way": "safe"}), true).unwrap(),
            Some(WipeMode::Secure)
        );
        assert_eq!(way(json!({}), false).unwrap(), None);
        assert_eq!(way(json!({"way": "quick"}), false).unwrap(), None);
        for (b, erase) in [
            (json!({"way": "safe"}), false),
            (json!({"way": "slow"}), true),
            (json!({"way": null}), true),
            (json!({"way": 1}), true),
        ] {
            assert_eq!(way(b, erase).unwrap_err().key, "request.json");
        }
    }

    #[test]
    fn a_share_is_never_above_all_of_it() {
        for (done, total, want) in [
            (0, 0, 0),
            (1, 3, 33),
            (3, 3, 100),
            (9, 3, 100),
            (u64::MAX, u64::MAX, 100),
        ] {
            assert_eq!(super::share(done, total), want);
        }
    }

    /// The person's files, photos and messages: nobody gets at them, or
    /// changes them, without the ALP-OS Password.
    #[test]
    fn files_photos_and_the_log_wait_for_the_password() {
        for route in [
            "home/background",
            "archive/check",
            "archive/check/stop",
            "log/save",
            "files/list",
            "files/view",
            "files/play",
            "files/info",
            "files/place",
            "files/tag",
            "files/undo",
            "gallery/trash/list",
            "gallery/trash/restore",
            "files/export/find",
            "files/export/start",
            "media/import/list",
        ] {
            assert!(!free_route(route), "{route}");
        }
        assert!(free_route("console/signin"));
        // Only the photo itself: choosing one needs the sign-in.
        assert!(free_route("home/background/photo"));
        assert!(!free_route("home/background"));
    }

    /// ADR 0057: every route needs the signed-in console, and the folder
    /// itself needs its own password on top.
    #[test]
    fn the_secret_folder_is_for_the_signed_in_console_only() {
        const ROUTES: [&str; 15] = [
            "create",
            "unlock",
            "password",
            "lock",
            "delete/confirm",
            "delete",
            "list",
            "find",
            "remove",
            "out",
            "move",
            "move/find",
            "move/go-on",
            "move/stop",
            "returned/delete",
        ];
        // Not signed in (the index is not open here): nothing answers.
        let shut = Live::new(chain::Store::new(
            std::env::temp_dir().join(format!("alpd-secret-{}", std::process::id())),
        ));
        for r in ROUTES {
            let (s, v) = call(&shut, "POST", &format!("secret/{r}"), "{}");
            assert!(matches!(s, 401 | 409), "{r}: {s} {v}");
        }
        assert_eq!(shut.state(false)["secret"], Value::Null);
        let l = live("secret");
        for r in ROUTES {
            assert_eq!(call(&l, "GET", &format!("secret/{r}"), "").0, 405, "{r}");
        }
        // Signed in, but nobody typed the folder's password.
        for r in ["list", "find", "remove", "out"] {
            let v = call(
                &l,
                "POST",
                &format!("secret/{r}"),
                r#"{"media": "x", "at": ["Cameras", "a", "b.jpg"]}"#,
            );
            assert_eq!(key(&v), (403, Some("secret.locked")), "{r}");
        }
        assert_eq!(call(&l, "GET", "secret/view", "").0, 403);
        assert_eq!(call(&l, "POST", "secret/view", "{}").0, 405);
        // Over TCP, where any program of this computer can ask, there is no
        // such thing at all.
        crate::console::as_tcp(|| {
            for r in ROUTES {
                let v = call(&l, "POST", &format!("secret/{r}"), "{}");
                assert_eq!(key(&v), (404, Some("request.not_found")), "{r}");
            }
            assert_eq!(call(&l, "GET", "secret/view", "").0, 404);
            assert_eq!(l.state(true)["secret"], Value::Null);
        });
        assert_ne!(l.state(true)["secret"], Value::Null);
        // Deleting needs a confirmation that was given for it, once.
        let v = call(&l, "POST", "secret/delete", r#"{"confirm": "x"}"#);
        assert_eq!(key(&v), (409, Some("format.confirm_stale")));
        // An import into it does not start as one into the archive.
        let v = call(
            &l,
            "POST",
            "media/import/look",
            r#"{"media": "x", "into": "secret"}"#,
        );
        assert_ne!(v.0, 202);
    }

    #[test]
    fn wrong_tries_are_waited_for_again_after_a_restart() {
        assert_eq!(Tries::after(0).wait(), 0);
        assert_eq!(Tries::after(4).wait(), 0);
        for (n, secs) in [(5, 30), (6, 60), (40, 3600)] {
            let t = Tries::after(n);
            assert_eq!(t.failures, n);
            assert!((secs - 1..=secs).contains(&t.wait()), "{n}: {}", t.wait());
        }
    }

    #[test]
    fn password_check_does_not_sign_in() {
        let l = live("pwcheck");
        let r = l.handle(&Request {
            method: "POST".into(),
            path: format!("{PREFIX}password/check"),
            body: br#"{"password": "right password"}"#.to_vec().into(),
            ..Request::default()
        });
        assert_eq!(r.status, 200);
        assert!(
            r.headers
                .iter()
                .all(|(k, _)| !k.eq_ignore_ascii_case("set-cookie"))
        );
        assert!(lock(&l.console).token.is_none());
        assert_eq!(
            call(&l, "POST", "password/check", r#"{"password": "x"}"#).0,
            403
        );
        assert_eq!(call(&l, "GET", "password/check", "").0, 405);
    }

    #[test]
    fn prefs_are_checked_saved_and_shown() {
        let l = live("prefs");
        let _ = std::fs::remove_file(&l.prefs_file);
        let st = l.state(true);
        assert_eq!(st["prefs"]["ui_scale"], Value::Null);
        assert_eq!(st["prefs"]["home_background"], "blue");
        assert!(st["display"]["auto_scale"].is_number());
        let f = st["features"].as_array().unwrap();
        assert!(f.contains(&json!("prefs")) && f.contains(&json!("status_levels")));
        // The clock: a plausible time and whether the network set it.
        assert!(f.contains(&json!("clock")));
        assert!(st["clock"]["now"].as_u64().unwrap() > 1_700_000_000);
        assert!(st["clock"]["synced"].is_boolean());
        assert_eq!(st["prefs"]["time_zone"], Value::Null);
        let (s, r) = call(&l, "POST", "prefs", r#"{"time_zone": "Etc/GMT-2"}"#);
        assert_eq!((s, &r["prefs"]["time_zone"]), (200, &json!("Etc/GMT-2")));
        assert_eq!(
            key(&call(&l, "POST", "prefs", r#"{"time_zone": "../x"}"#)),
            (422, Some("prefs.invalid"))
        );
        let (s, r) = call(&l, "POST", "prefs", r#"{"ui_scale": 1.25}"#);
        assert_eq!((s, &r["prefs"]["ui_scale"]), (200, &json!(1.25)));
        assert_eq!(prefs::Prefs::load_from(&l.prefs_file).ui_scales[0].1, 125);
        assert_eq!(
            key(&call(&l, "POST", "prefs", r#"{"ui_scale": 3.5}"#)),
            (422, Some("prefs.invalid"))
        );
        assert_eq!(
            key(&call(&l, "POST", "prefs", r#"{"wallpaper": "https://x"}"#)),
            (422, Some("prefs.invalid"))
        );
        assert_eq!(l.state(true)["prefs"]["ui_scale"], 1.25);
        assert_eq!(call(&l, "GET", "prefs", "").0, 405);
        let _ = std::fs::remove_file(&l.prefs_file);
    }

    /// People in photos (ADR 0052): announced only where the image has
    /// alp-faces; without it every call says so; never a free route.
    #[test]
    fn faces_need_the_program_and_a_signed_in_console() {
        let l = live("faces");
        let f = l.state(true)["features"].clone();
        let has = f.as_array().unwrap().contains(&json!("faces"));
        assert_eq!(has, std::path::Path::new(live_faces::BIN).is_file());
        if !has {
            assert_eq!(
                key(&call(&l, "GET", "faces/review", "")),
                (404, Some("faces.missing"))
            );
            assert_eq!(
                key(&call(&l, "POST", "faces/on", "{}")),
                (404, Some("faces.missing"))
            );
        }
        assert_eq!(
            key(&call(&l, "POST", "faces/sync", "{}")),
            (404, Some("request.not_found"))
        );
        assert_eq!(key(&call(&l, "POST", "faces/review", "{}")).0, 405);
        // The gate: every faces/ call needs the signed-in console.
        for r in ["faces/review", "faces/on", "faces/sync"] {
            assert!(!free_route(r), "{r}");
        }
    }

    /// `clock/base`: the answer about the hardware clock moves the clock
    /// through `clock_set` and is kept; never once the network set it.
    #[test]
    fn the_hardware_clock_answer_is_applied_and_kept() {
        let l = live("clockbase");
        let _ = std::fs::remove_file(&l.prefs_file);
        let f = l.state(true)["features"].clone();
        for name in ["clock_sync", "clock_base", "lock_hide", "home_hide"] {
            assert!(f.as_array().unwrap().contains(&json!(name)), "{name}");
        }
        assert_eq!(call(&l, "GET", "clock/base", "").0, 405);
        assert_eq!(call(&l, "GET", "clock/sync", "").0, 405);
        assert_eq!(
            key(&call(&l, "POST", "clock/base", r#"{"local": "yes"}"#)),
            (400, Some("request.json"))
        );
        if clock::synced() {
            // A test machine whose own clock is set from the network.
            assert_eq!(
                key(&call(&l, "POST", "clock/base", r#"{"local": true}"#)),
                (409, Some("clock.synced"))
            );
            return;
        }
        assert_eq!(
            key(&call(&l, "POST", "clock/base", r#"{"local": true}"#)),
            (409, Some("clock.no_zone"))
        );
        call(&l, "POST", "prefs", r#"{"time_zone": "Etc/GMT-7"}"#);
        lock(&CLOCK_CALLS).clear();
        let (s, r) = call(&l, "POST", "clock/base", r#"{"local": true}"#);
        assert_eq!((s, &r["prefs"]["clock_local"]), (200, &json!(true)));
        assert!(prefs::Prefs::load_from(&l.prefs_file).clock_local);
        let (s, r) = call(&l, "POST", "clock/base", r#"{"local": false}"#);
        assert_eq!((s, &r["prefs"]["clock_local"]), (200, &json!(false)));
        assert_eq!(
            *lock(&CLOCK_CALLS),
            vec![Some("Etc/GMT-7".to_string()), None]
        );
        let _ = std::fs::remove_file(&l.prefs_file);
    }

    /// `clock/hand`: what the next start adds to the hardware clock is kept,
    /// until the internet's time is wanted again.
    #[test]
    fn a_time_set_by_hand_is_kept_for_the_next_start() {
        let l = live("clockhand");
        let _ = std::fs::remove_file(&l.prefs_file);
        let kept = || prefs::Prefs::load_from(&l.prefs_file);
        for bad in [
            r#"{}"#,
            r#"{"at": "now"}"#,
            r#"{"at": -5}"#,
            r#"{"at": 1.5}"#,
        ] {
            assert_eq!(key(&call(&l, "POST", "clock/hand", bad)).0, 400, "{bad}");
        }
        let (s, r) = call(&l, "POST", "clock/hand", r#"{"at": 1798769800}"#);
        assert!(s == 200 && r["clock"]["by_hand"].is_boolean());
        assert_eq!(kept().clock_hand, Some(7200));
        assert_eq!(
            key(&call(&l, "POST", "clock/hand", r#"{"at": 0}"#)),
            (500, Some("clock.not_set"))
        );
        assert_eq!(
            key(&call(&l, "POST", "clock/hand", r#"{"at": 1900000000}"#)),
            (409, Some("clock.far"))
        );
        assert_eq!(kept().clock_hand, Some(7200), "what was kept stays");
        let sure = r#"{"at": 1900000000, "sure": true}"#;
        assert_eq!(call(&l, "POST", "clock/hand", sure).0, 200);
        // Once the internet has set the clock, a start without it does not
        // go back to the time by hand.
        let by_hand = kept().clock_hand;
        l.clock_confirmed(false);
        assert!(by_hand.is_some() && kept().clock_hand == by_hand);
        l.clock_confirmed(true);
        assert_eq!(kept().clock_hand, None);
        assert_eq!(lock(&l.prefs).clock_hand, None);
        call(&l, "POST", "clock/hand", r#"{"at": 1798769800}"#);
        assert_eq!(call(&l, "POST", "clock/hand", r#"{"at": null}"#).0, 200);
        assert_eq!(kept().clock_hand, None);
        let _ = std::fs::remove_file(&l.prefs_file);
    }

    /// The names of the archive's disks are not sent to a locked console,
    /// not inside a sentence either.
    #[test]
    fn a_locked_console_gets_no_disk_names() {
        let mut a = json!({
            "disks": ["WDC Red (2.0 TB)"], "missing_disks": ["WDC Red (2.0 TB)"],
            "adding": {"state": "away", "disk": "Seagate (4.0 TB)", "first": "WDC Red (2.0 TB)"},
            "error": {"message": "The archive could not be opened because WDC Red (2.0 TB) is not connected."}});
        mask_disks(&mut a);
        let said = format!("{a} {:?}", disk_add::alert_of(&a["adding"]));
        assert!(!said.contains("Red") && !said.contains("Seagate"), "{said}");
        assert!(
            said.contains("because W•••••••• is not connected"),
            "{said}"
        );
        // Nothing there: nothing made up.
        let mut none = json!({"state": "none", "disks": [], "adding": null, "error": null});
        let before = none.clone();
        mask_disks(&mut none);
        assert_eq!(none, before);
    }

    /// Only work on another disk leaves the archive's own state alone.
    #[test]
    fn work_beside_the_archive_is_known() {
        for id in ["disk.check", "disk.format", "disk.rename"] {
            assert!(other_disk(id), "{id}");
        }
        for id in ["archive.create", "archive.encrypt", "disk.prepare", "reset"] {
            assert!(!other_disk(id), "{id}");
        }
    }

    /// A job whose work falls (a bug) is not "running" for ever.
    #[test]
    fn a_job_that_falls_fails() {
        let l = live("job-falls");
        *lock(&l.archive_job) = Some(Job::start("disk.format", "erase", "Erasing", Some(0)));
        let res = l.drive("disk.format", |_| panic!("a bug"));
        assert!(
            matches!(&res, Err(job::End::Failed { code, .. }) if *code == alp_live::format::CODE_FORMAT_FAILED)
        );
        l.finish(&res);
        assert!(!Job::running(&lock(&l.archive_job)));
    }

    /// What the person chose to hide on the lock screen is not sent to a
    /// locked console, and the screen is told which items those are.
    #[test]
    fn hidden_lock_screen_items_are_not_sent() {
        let full = || {
            json!({"console": {"state": "open"}, "hardware": {},
            "archive": {"free_bytes": 5, "size_bytes": 9, "space": "ok"},
            "index": {"free_bytes": 2, "size_bytes": 3, "space": "ok"},
            "network": {"ports": [{"ssid": "Home"}]},
            "phone": {"photos": 3, "phones": 2, "last_upload": "2026-11-01T00:00:00Z",
                      "devices": [{"id": "a", "name": "Blue phone"}]},
            "chain": {}})
        };
        let mut v = full();
        locked_view(&mut v, &[]);
        assert_eq!(v["console"]["hidden"], json!([]));
        assert_eq!(
            (&v["phone"]["photos"], &v["phone"]["phones"]),
            (&json!(3), &json!(2))
        );
        assert_eq!(v["archive"]["free_bytes"], 5);
        let mut v = full();
        locked_view(&mut v, &["phones", "network", "space", "backup"]);
        assert_eq!(
            v["console"]["hidden"],
            json!(["phones", "network", "space", "backup"])
        );
        assert_eq!(v["phone"]["devices"], json!([]));
        // The phone count always shows (owner 2026-11-25); names do not.
        assert_eq!(
            (&v["phone"]["photos"], &v["phone"]["phones"]),
            (&json!(0), &json!(2))
        );
        assert_eq!(v["phone"]["last_upload"], Value::Null);
        assert_eq!(v["network"]["ports"][0]["ssid"], Value::Null);
        assert_eq!(v["archive"]["free_bytes"], Value::Null);
        assert_eq!(v["index"]["size_bytes"], Value::Null);
        // The level stays: the lock screen still says when room runs out.
        assert_eq!(v["archive"]["space"], "ok");
        let text = v.to_string();
        assert!(!text.contains("Home") && !text.contains("Blue"));
    }

    #[test]
    fn a_screen_mode_goes_back_unless_kept() {
        let l = live("display");
        lock(&RANDR_CALLS).clear();
        let (s, r) = call(&l, "GET", "display/modes", "");
        assert_eq!(s, 200);
        assert_eq!(r["modes"][0]["native"], true);
        assert_eq!(r["modes"][1]["width"], 1280);
        assert_eq!(
            key(&call(&l, "POST", "display/mode", r#"{"id": 9}"#)),
            (404, Some("display.not_found"))
        );
        assert_eq!(
            key(&call(&l, "POST", "display/mode/keep", "{}")),
            (409, Some("display.no_pending"))
        );
        // Not kept: back after the wait.
        let (s, r) = call(&l, "POST", "display/mode", r#"{"id": 1}"#);
        assert_eq!(s, 200);
        assert!(r["revert_in"].is_number());
        assert_eq!(
            key(&call(&l, "POST", "display/mode", r#"{"id": 0}"#)),
            (409, Some("display.busy"))
        );
        std::thread::sleep(Duration::from_millis(700));
        let calls: Vec<String> = lock(&RANDR_CALLS)
            .iter()
            .filter(|a| a.first().is_some_and(|x| x == "--output"))
            .map(|a| a[3].clone())
            .collect();
        assert_eq!(calls, ["1280x720@60.000Hz", "1920x1080@60.000Hz"]);
        assert!(lock(&l.display_pending).is_none());
        assert!(l.front().key().ends_with("@1920"));
        // Revert at once: back now, and the timer does nothing more.
        assert_eq!(call(&l, "POST", "display/mode", r#"{"id": 1}"#).0, 200);
        assert_eq!(call(&l, "POST", "display/mode/revert", "{}").0, 200);
        assert_eq!(
            key(&call(&l, "POST", "display/mode/revert", "{}")),
            (409, Some("display.no_pending"))
        );
        std::thread::sleep(Duration::from_millis(700));
        let sets: Vec<String> = lock(&RANDR_CALLS)
            .iter()
            .filter(|a| a.first().is_some_and(|x| x == "--output"))
            .map(|a| a[3].clone())
            .collect();
        assert_eq!(sets.len(), 4);
        assert_eq!(sets[3], "1920x1080@60.000Hz");
        // Kept: no going back.
        assert_eq!(call(&l, "POST", "display/mode", r#"{"id": 1}"#).0, 200);
        assert_eq!(call(&l, "POST", "display/mode/keep", "{}").0, 200);
        // The scale is now that of the new resolution, also for a screen that
        // does not say who it is.
        assert!(l.front().key().ends_with("@1280"));
        std::thread::sleep(Duration::from_millis(700));
        let sets = lock(&RANDR_CALLS)
            .iter()
            .filter(|a| a.first().is_some_and(|x| x == "--output"))
            .count();
        assert_eq!(sets, 5);
        let _ = std::fs::remove_file(&l.prefs_file);
    }

    #[test]
    fn setup_waits_an_hour_but_not_forever() {
        let five = Duration::from_secs(300);
        assert_eq!(console_idle(five, false), five);
        assert_eq!(console_idle(five, true), SETUP_IDLE);
        let two_hours = Duration::from_secs(7200);
        assert_eq!(console_idle(two_hours, true), two_hours);
    }

    #[test]
    fn the_terminal_locks_with_the_console_lock_after() {
        let l = live("term-idle");
        {
            let mut c = lock(&l.console);
            c.token = Some(zeroize::Zeroizing::new("t".into()));
            c.last = Instant::now().checked_sub(Duration::from_secs(400));
        }
        // Default 300 s: 400 s idle is locked.
        assert!(!l.console_fresh());
        // Lock after 15 minutes: still signed in.
        lock(&l.prefs).idle_lock_seconds = 900;
        assert!(l.console_fresh());
        // Lock after 1 minute.
        lock(&l.prefs).idle_lock_seconds = 60;
        assert!(!l.console_fresh());
        assert_eq!(l.idle_lock(), Duration::from_secs(60));
    }

    #[test]
    fn the_maintenance_terminal_needs_the_password_each_time() {
        let l = live("admin-shell");
        // Only POST.
        assert_eq!(call(&l, "GET", "admin-shell/start", "").0, 405);
        assert_eq!(call(&l, "GET", "admin-shell/stop", "").0, 405);
        // No password field, or a wrong one: refused, and wrong ones count.
        let (s, e) = call(&l, "POST", "admin-shell/start", "{}");
        assert_eq!((s, e["error"]["key"].as_str()), (400, Some("request.json")));
        let (s, e) = call(&l, "POST", "admin-shell/start", r#"{"pts": 3}"#);
        assert_eq!((s, e["error"]["key"].as_str()), (400, Some("request.json")));
        // The window's pty is needed (ADR 0047); a missing or odd one is
        // a bad request, not a password try.
        for body in [
            r#"{"password": "nope"}"#,
            r#"{"password": "nope", "pts": "3"}"#,
            r#"{"password": "nope", "pts": -1}"#,
        ] {
            let (s, e) = call(&l, "POST", "admin-shell/start", body);
            assert_eq!((s, e["error"]["key"].as_str()), (400, Some("request.json")));
        }
        for _ in 0..5 {
            let (s, e) = call(
                &l,
                "POST",
                "admin-shell/start",
                r#"{"password": "nope", "pts": 3}"#,
            );
            assert_eq!(
                (s, e["error"]["key"].as_str()),
                (403, Some("password.wrong"))
            );
        }
        // The same wait as sign-in, also for the right password now.
        let (s, e) = call(
            &l,
            "POST",
            "admin-shell/start",
            r#"{"password": "right password", "pts": 3}"#,
        );
        assert_eq!(
            (s, e["error"]["key"].as_str()),
            (429, Some("password.wait"))
        );
        assert_eq!(
            call(
                &l,
                "POST",
                "console/signin",
                r#"{"password": "right password"}"#
            )
            .0,
            429
        );
    }

    #[test]
    fn the_right_password_reaches_the_unit_check() {
        let l = live("admin-shell-ok");
        let (s, e) = call(
            &l,
            "POST",
            "admin-shell/start",
            r#"{"password": "right password", "pts": 3}"#,
        );
        // This machine has no unit: the check passed and nothing started.
        assert_eq!(
            (s, e["error"]["key"].as_str()),
            (404, Some("admin_shell.unavailable"))
        );
        assert_eq!(call(&l, "POST", "admin-shell/stop", "{}").0, 200);
        let (_, st) = call(&l, "GET", "state", "");
        assert_eq!(st["admin_shell"]["state"], "off");
    }

    #[test]
    fn the_settings_terminal_is_not_on_a_system_without_its_unit() {
        let l = live("user-shell");
        // This machine has no alp-user-shell@.service: no feature, no route.
        let (_, st) = call(&l, "GET", "state", "");
        assert!(
            !st["features"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f == "user_shell")
        );
        assert_eq!(st["user_shell"]["state"], "off");
        assert_eq!(st["user_shell"]["archive"], false);
        assert!(st["user_shell"]["space"].is_null());
        let (s, _) = call(
            &l,
            "POST",
            "user-shell/start",
            r#"{"password": "right password", "pts": 3}"#,
        );
        assert_eq!(s, 404);
    }

    #[test]
    fn the_maintenance_login_switch_needs_no_sign_in() {
        let l = live("tty2");
        // Not signed in: the login on tty2 asks admin's password itself.
        // No logind here, so the switch itself fails (500), never 401.
        let (s, e) = call(&l, "POST", "console/tty2", "{}");
        assert!(
            s == 200 || (s == 500 && e["error"]["key"] == "console.tty2"),
            "{s} {e}"
        );
        assert_eq!(call(&l, "POST", "console/tty2", "x").0, 400);
        assert_eq!(call(&l, "GET", "console/tty2", "").0, 405);
    }

    #[test]
    fn the_disks_to_change_are_a_list_or_nothing_opens() {
        assert!(change_list(&Value::Null).unwrap().is_empty());
        assert_eq!(change_list(&json!(["a", "b"])).unwrap(), ["a", "b"]);
        for v in [json!("a"), json!([1]), json!({}), json!(true)] {
            assert_eq!(change_list(&v).unwrap_err().key, "request.json");
        }
    }

    #[test]
    fn typing_keeps_only_a_signed_in_console_open() {
        let l = live("admin-shell-use");
        // Signed out: nothing is revived.
        l.console_in_use();
        assert!(lock(&l.console).last.is_none());
        {
            let mut c = lock(&l.console);
            c.token = Some(zeroize::Zeroizing::new("t".into()));
            c.last = Instant::now().checked_sub(Duration::from_secs(200));
        }
        l.console_in_use();
        assert!(lock(&l.console).last.unwrap().elapsed() < Duration::from_secs(5));
        // Expired (default lock after 300 s): stays expired.
        lock(&l.console).last = Instant::now().checked_sub(Duration::from_secs(400));
        l.console_in_use();
        assert!(!l.console_fresh());
    }
}

#[cfg(test)]
#[path = "live_api_random_hex_tests.rs"]
mod live_api_random_hex_tests;

#[path = "live_api_network.rs"]
mod network;

#[path = "live_api_disk_add.rs"]
mod disk_add;
#[path = "live_api_keyboard.rs"]
mod keyboard;
#[path = "live_api_sound.rs"]
mod speakers;

#[path = "live_api_screen.rs"]
mod screen;

#[path = "live_api_gpu.rs"]
mod cards;

#[path = "live_api_work.rs"]
mod work_list;

#[cfg(test)]
#[path = "live_api_status_table.rs"]
mod live_api_status_table;
