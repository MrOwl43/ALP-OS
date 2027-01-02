// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Gallery > Smart search (ADR 0056; `docs/plans/0.3-smart-search.md`,
//! part 3 and the wiring list): alpd's side of the switch.
//!
//! - **On by default** where the box can run it (owner, 2026-12-22; plan
//!   part 3 item 5, wiring item 7): the first time the index is open on a
//!   box with a hardware rating of 4 or more and enough memory, the switch
//!   is turned on once ([`CHOSEN_PATH`] remembers that it was). Below that
//!   there is no switch. The person can turn it off; it then stays off.
//! - The model server (`alp-ml.service`) has no `[Install]`: alpd starts it
//!   only while the switch is on and the photo service runs, and stops it
//!   with the photo service or the switch. It also waits until the photo
//!   service answers and holds a first photo (field report 0.3.3: it
//!   started, and heated the computer, with an empty gallery).
//! - The steps and their order come from [`alp_ml::switch`] (`plan_on`,
//!   `plan_off`); this module carries them out. Before anything starts,
//!   the start gate is asked ([`gate`]): while a graphics card is there and
//!   cannot be used yet, smart search waits (ADR 0060, `live_api_gpu.rs`).
//! - Turning on or off loses nothing (the numbers the photo service keeps
//!   stay in the encrypted index), so neither asks for the password.
//! - Background work is on the live panel (ADR 0061): turning on as
//!   "Starting smart search" ([`Ml::spawn_on`]), with the gate's wait when
//!   it waits; the look at the photos afterwards is the photo service's
//!   `smartSearch` queue, which the panel reads by itself. `ml/status`
//!   says the same on the Smart search row.
//! - What is told is what was counted (ADR 0094): [`Seen`] is one look at
//!   the model server, the photo service's queue and its database, taken in
//!   the background; a request only reads the last one. What is not known is
//!   "starting", never "ready".
//! - The person can stop the scan (`ml/scan/stop`): the photo service's
//!   queue stands still, the model server goes on, and what was looked at
//!   can be searched.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use alp_live::fail::Fail;
use alp_live::immich::{Looked, Waiting};
use alp_live::work::{self, Kind, Wait, Work};
use alp_live::{http, immich, immich_restore, index, job};
use alp_ml::health::{Files, Report};
use alp_ml::models::{self, Spec};
use alp_ml::switch::{
    self, ENABLED_PATH, ENV_PATH, Gate, MODEL_PATH, Phase, Plan, SCAN_PATH, StartGate, Status, Step,
};
use serde_json::{Value, json};

use crate::console::{Request, Response};

/// The model server (image/ml, `just _stage-ml`, installed profile).
pub const BIN: &str = "/usr/bin/alp-ml";
pub const UNIT: &str = "alp-ml.service";
/// Where it listens (only on loopback; `alp-ml serve`).
const ADDR: &str = "127.0.0.1:3003";
/// Written once the switch was set: by the default at the first start, or
/// by the person. Its absence means "not decided yet" (in the index, next
/// to [`ENABLED_PATH`]).
pub const CHOSEN_PATH: &str = "/var/lib/alp-index/alp/ml/chosen";

const CODE_FAILED: &str = "ALP-APP-102";
/// The work ended by a bug.
const FELL: &str = "it stopped because of an error";
const CODE_MISSING: &str = "ALP-APP-103";

/// Why smart search waits for the graphics card (a text key), kept up to
/// date by `live_api_gpu.rs`. `None`: it may start.
static CARD_WAIT: Mutex<Option<&'static str>> = Mutex::new(None);

struct CardGate;

impl StartGate for CardGate {
    fn check(&self) -> Gate {
        match *lock(&CARD_WAIT) {
            Some(key) => Gate::Wait { key: key.into() },
            None => Gate::Go,
        }
    }
}

/// The one place the start gate is chosen: the graphics card's (ADR 0060).
pub fn gate() -> &'static (dyn StartGate + Sync) {
    &CardGate
}

/// The answer about the card, or what looks at the photos, changed: a
/// running model server ends, and [`Ml::tick`] starts it again when it may.
pub fn card_changed(wait: Option<&'static str>) {
    *lock(&CARD_WAIT) = wait;
    if unit_active(UNIT) {
        eprintln!("alpd: smart search: the model server stops for the graphics card");
        Real.stop_server();
    }
}

/// Is smart search in this image?
pub fn available() -> bool {
    Path::new(BIN).is_file()
}

/// What the switch touches outside alpd: systemd, files, the photo
/// service. Behind a trait so the order and the conditions are tested.
pub trait Sys: Send + Sync {
    fn photos_running(&self) -> bool;
    /// The gallery is being brought back, or waits for that: the photo
    /// service may run, and is not restarted for smart search meanwhile.
    fn restoring(&self) -> bool;
    /// How many photos the photo service holds; `None` while it does not
    /// answer (its unit runs long before it does).
    fn photos_kept(&self) -> Option<u64>;
    /// The photo service answers its API (after a restart).
    fn wait_photos_ready(&self) -> bool;
    /// Waits for a moment in which no photo arrives, before a restart of
    /// the photo service cuts it off.
    fn wait_quiet(&self);
    /// The model server runs, or systemd is about to start it (again).
    fn server_active(&self) -> bool;
    fn server_failed(&self) -> bool;
    fn start_server(&self) -> bool;
    fn stop_server(&self);
    /// What the model server says about itself; `None`: no answer.
    fn health(&self) -> Option<Report>;
    /// The model server answers and its models are complete (after its start).
    fn wait_server_ready(&self) -> Result<(), String>;
    fn restart_photos(&self) -> bool;
    /// `false`: a run is going on already, nothing was started.
    fn index(&self, all: bool) -> Result<bool, String>;
    /// The photo service's queue; `None`: it does not say.
    fn waiting(&self) -> Option<Waiting>;
    /// The photos that can be searched, counted; `None`: not known.
    fn looked(&self) -> Option<Looked>;
    /// Lets the look at the photos stand still, or go on.
    fn pause(&self, pause: bool) -> Result<(), String>;
    /// MemTotal in bytes.
    fn memory(&self) -> u64;
    fn read(&self, path: &str) -> Option<String>;
    fn write(&self, path: &str, text: &str, mode: u32) -> Result<(), String>;
    fn remove(&self, path: &str);
    /// Certainly no such file: one that cannot be read is not "never
    /// written" (audit K008-04).
    fn absent(&self, path: &str) -> bool {
        self.read(path).is_none()
    }
}

/// The person turned smart search off while it is still being turned on: the
/// waits of that end (audit K008-05).
static GIVE_UP: AtomicBool = AtomicBool::new(false);
/// How long "off" waits for that.
const GIVE_UP_WITHIN: Duration = Duration::from_secs(12);

/// The box: systemd, the photo service's API, the real files.
pub struct Real;

impl Sys for Real {
    fn absent(&self, path: &str) -> bool {
        std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    }
    /// Not while its gallery is brought back: the restart here would cut that.
    fn photos_running(&self) -> bool {
        unit_active(immich::UNIT) && !immich_restore::pending()
    }
    fn restoring(&self) -> bool {
        immich_restore::pending()
    }
    fn photos_kept(&self) -> Option<u64> {
        immich::photos_kept()
    }
    fn wait_photos_ready(&self) -> bool {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(600) && !GIVE_UP.load(Ordering::SeqCst) {
            if immich::answers_after_restart() {
                return true;
            }
            std::thread::sleep(Duration::from_secs(5));
        }
        false
    }
    fn wait_quiet(&self) {
        let start = Instant::now();
        let (mut last, mut same) = (self.photos_kept(), 0);
        while same < 4 && !GIVE_UP.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_secs(5));
            let now = self.photos_kept();
            same = if now == last { same + 1 } else { 0 };
            // A phone that sends for hours: right after a photo came in.
            if start.elapsed() > QUIET_FOR && now != last {
                return;
            }
            last = now;
        }
    }
    fn server_active(&self) -> bool {
        // "activating" also while systemd waits to start it again.
        unit_state(UNIT).is_some_and(|s| matches!(s.as_str(), "active" | "activating"))
    }
    fn server_failed(&self) -> bool {
        systemctl_ok(&["is-failed", "--quiet", UNIT])
    }
    fn start_server(&self) -> bool {
        systemctl_ok(&["reset-failed", UNIT]);
        systemctl_ok(&["start", "--no-block", UNIT])
    }
    fn stop_server(&self) {
        systemctl_ok(&["stop", "--no-block", UNIT]);
    }
    fn health(&self) -> Option<Report> {
        let r = http::request_within(2, ADDR, "GET", "/status", &[], None).ok()?;
        serde_json::from_slice(&r.body)
            .ok()
            .filter(|_| r.status == 200)
    }
    fn wait_server_ready(&self) -> Result<(), String> {
        // It reads all its models first, which takes a while from a hard disk.
        let t = Instant::now();
        let mut wait = Duration::from_secs(60);
        while t.elapsed() < wait && !GIVE_UP.load(Ordering::SeqCst) {
            match self.health() {
                Some(r) => match r.files {
                    Files::Ok => return Ok(()),
                    Files::Bad => {
                        // It checks them once: only a new start looks again.
                        systemctl_ok(&["stop", UNIT]);
                        return Err(r.error.unwrap_or_default());
                    }
                    Files::Checking => wait = Duration::from_secs(600),
                },
                None if self.server_failed() => break,
                None => {}
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        Err("the model server does not answer".into())
    }
    fn restart_photos(&self) -> bool {
        immich::restart_server()
    }
    fn index(&self, all: bool) -> Result<bool, String> {
        immich::start_smart_search(all).map_err(|f| f.message)
    }
    fn waiting(&self) -> Option<Waiting> {
        immich::smart_search_waiting()
    }
    fn looked(&self) -> Option<Looked> {
        immich::looked()
    }
    fn pause(&self, pause: bool) -> Result<(), String> {
        immich::pause_smart_search(pause).map_err(|f| f.message)
    }
    fn memory(&self) -> u64 {
        memory()
    }
    fn read(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }
    fn write(&self, path: &str, text: &str, mode: u32) -> Result<(), String> {
        write_atomic(Path::new(path), text, mode)
    }
    fn remove(&self, path: &str) {
        let _ = std::fs::remove_file(path);
    }
}

/// How long a restart of the photo service waits for a quiet moment.
const QUIET_FOR: Duration = Duration::from_secs(180);

/// One look at what smart search does.
#[derive(Debug, Clone)]
struct Seen {
    at: Instant,
    /// How long the look took: a slow computer is asked less often.
    took: Duration,
    running: bool,
    failed: bool,
    /// The gallery holds no photo (asked while the model server is off).
    empty: bool,
    health: Option<Report>,
    waiting: Option<Waiting>,
    looked: Option<Looked>,
}

impl Seen {
    fn look(sys: &dyn Sys) -> Seen {
        let at = Instant::now();
        let running = sys.server_active();
        let waiting = sys.waiting();
        Seen {
            at,
            running,
            failed: !running && sys.server_failed(),
            empty: !running && sys.photos_kept() == Some(0),
            health: running.then(|| sys.health()).flatten(),
            waiting,
            // One that does not answer is starting: its database is, too.
            looked: waiting.and_then(|_| sys.looked()),
            took: at.elapsed(),
        }
    }

    fn healthy(&self) -> bool {
        self.health.as_ref().is_some_and(|h| h.files == Files::Ok)
    }

    /// The photo service has nothing left to look at.
    fn idle(&self) -> bool {
        self.waiting.is_some_and(|w| w.photos == 0 && w.before == 0)
    }
}

/// How fast it goes, from the looks of the last hour.
#[derive(Debug, Default)]
struct Pace {
    seen: VecDeque<(Instant, u64)>,
    /// When the number of photos that can be searched last grew.
    grew: Option<Instant>,
}

/// A speed from less time than this would jump about.
const PACE_FROM: Duration = Duration::from_secs(300);
const PACE_OVER: Duration = Duration::from_secs(3600);

impl Pace {
    fn note(&mut self, s: &Seen) {
        let Some(done) = s.looked.map(|l| l.done) else {
            return;
        };
        match self.seen.back() {
            // Fewer than before: photos were deleted, or the model changed.
            Some((_, last)) if done < *last => self.seen.clear(),
            Some((_, last)) if done > *last => self.grew = Some(s.at),
            _ => {}
        }
        if s.idle() || s.waiting.is_some_and(|w| w.paused) {
            // The time without work is no part of the speed.
            self.seen.clear();
        }
        self.seen.push_back((s.at, done));
        while self
            .seen
            .front()
            .is_some_and(|(t, _)| s.at.duration_since(*t) > PACE_OVER)
        {
            self.seen.pop_front();
        }
    }

    fn per_hour(&self) -> Option<u64> {
        let ((t0, n0), (t1, n1)) = (self.seen.front()?, self.seen.back()?);
        let secs = t1.duration_since(*t0);
        (secs >= PACE_FROM && n1 > n0).then(|| (n1 - n0) * 3600 / secs.as_secs())
    }
}

/// Turning on that failed by itself (not from the screen). The tick tries
/// again ([`RETRY_AFTER`]): at the first start the photo service is often
/// still busy (QA 0.3.0 #8).
#[derive(Debug, Default, Clone, Copy)]
struct Retry {
    tries: usize,
    /// The last failure; `None`: none, or it is being tried again.
    at: Option<Instant>,
    /// The model server ended again and again, lately. One that then starts
    /// is no success yet: the waits go on growing.
    fell: Option<Instant>,
}

impl Retry {
    fn wait(&self) -> Duration {
        RETRY_AFTER[self.tries.min(RETRY_AFTER.len() - 1)]
    }

    fn worked(&mut self) {
        self.at = None;
        if self
            .fell
            .is_none_or(|t| t.elapsed() > Duration::from_secs(24 * 3600))
        {
            *self = Retry::default();
        }
    }
}

/// The photos that were left out, as the tick last asked for them.
#[derive(Debug, Default, Clone, Copy)]
struct Asked {
    /// When it asks next without a new reason; `None`: now.
    next: Option<Instant>,
    /// How often it asked for these same photos.
    tries: u32,
    /// How many there were: as many as now means that asking did not help.
    open: Option<u64>,
}

impl Asked {
    fn wait(&mut self, d: Duration) {
        self.next = Instant::now().checked_add(d);
    }
}

/// The switch's own state in alpd.
pub struct Ml {
    sys: Arc<dyn Sys>,
    /// `ml/on`, `ml/off` or the tick is working (in the background).
    working: Arc<AtomicBool>,
    /// Of that: turning on.
    turning_on: Arc<AtomicBool>,
    /// The last step that failed, until the next on or off.
    failed: Arc<Mutex<Option<String>>>,
    /// The live panel's line (ADR 0061) while turning on waits for the
    /// start gate (the graphics card): kept so the line stays.
    held: Arc<Mutex<Option<Work>>>,
    retry: Arc<Mutex<Retry>>,
    asked: Arc<Mutex<Asked>>,
    seen: Arc<Mutex<Option<Seen>>>,
    pace: Arc<Mutex<Pace>>,
    /// A look is being taken.
    looking: Arc<AtomicBool>,
}

/// A look is this old at most when somebody asks.
const FRESH: Duration = Duration::from_secs(4);
/// Older than this it says nothing any more.
const STALE: Duration = Duration::from_secs(60);
/// How long the answer waits for the first look.
const FIRST_LOOK: Duration = Duration::from_millis(1500);
/// The tick looks this often while photos wait, and while none do.
const LOOK_BUSY: Duration = Duration::from_secs(120);
const LOOK_IDLE: Duration = Duration::from_secs(300);

/// How long until the photos that were left out are asked for again, when
/// asking did not help. The photo service tries each photo once: one that came
/// while the model server was off, starting or ended was never found again.
const MISSED_EVERY: Duration = Duration::from_secs(3600);
/// Half as often each time, down to this: a photo that never works out does
/// not keep a quiet computer busy.
const MISSED_LAST: Duration = Duration::from_secs(24 * 3600);
/// The same after a start, and while the photo service is busy.
const MISSED_SOON: Duration = Duration::from_secs(300);

/// Waits before the tick turns smart search on again after a failure; the
/// last one again and again, so that it never stays off by itself.
pub const RETRY_AFTER: [Duration; 6] = [
    Duration::from_secs(120),
    Duration::from_secs(300),
    Duration::from_secs(900),
    Duration::from_secs(3600),
    Duration::from_secs(4 * 3600),
    Duration::from_secs(24 * 3600),
];

static LIVE: LazyLock<Ml> = LazyLock::new(|| Ml::new(Arc::new(Real)));

impl Ml {
    pub fn new(sys: Arc<dyn Sys>) -> Self {
        Ml {
            sys,
            working: Arc::default(),
            turning_on: Arc::default(),
            failed: Arc::default(),
            held: Arc::default(),
            retry: Arc::default(),
            asked: Arc::default(),
            seen: Arc::default(),
            pace: Arc::default(),
            looking: Arc::default(),
        }
    }

    /// Takes a look now.
    fn look(&self) {
        if self.looking.swap(true, Ordering::SeqCst) {
            return;
        }
        look_into(self.sys.as_ref(), &self.seen, &self.pace, &self.looking);
    }

    /// The last look; one that is getting old is renewed in the background,
    /// so that no request waits for a busy photo service.
    /// `now`: for a page that shows it, else for one that only passes by.
    fn seen(&self, now: bool) -> Option<Seen> {
        let old = lock(&self.seen).clone();
        let age = old.as_ref().map(|s| s.at.elapsed());
        let fresh = if now { FRESH } else { STALE };
        let every = old.as_ref().map_or(fresh, |s| fresh.max(s.took * 5));
        if age.is_none_or(|a| a >= every) && !self.looking.swap(true, Ordering::SeqCst) {
            let (sys, seen, pace, looking) = (
                self.sys.clone(),
                self.seen.clone(),
                self.pace.clone(),
                self.looking.clone(),
            );
            std::thread::spawn(move || look_into(sys.as_ref(), &seen, &pace, &looking));
        }
        if now && age.is_none_or(|a| a >= STALE) {
            let t = Instant::now();
            while self.looking.load(Ordering::SeqCst) && t.elapsed() < FIRST_LOOK {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        lock(&self.seen)
            .clone()
            // Until its successor is there: that starts late and takes long
            // on a slow computer.
            .filter(|s| s.at.elapsed() < 2 * STALE + s.took * 7)
    }

    /// Photos that can be looked at and were not are asked for: at once when
    /// there are other ones than the last time, else more and more rarely.
    fn ask_for_missed(&self, s: &Seen) {
        // The lock is let go while the photo service is asked, which can take
        // long: the state answer reads it.
        let was = *lock(&self.asked);
        let due = was.next.is_none_or(|t| Instant::now() >= t);
        // A server that does not answer would leave them all out again.
        if !s.healthy() || !s.idle() {
            if due {
                lock(&self.asked).wait(MISSED_SOON);
            }
            return;
        }
        let open = s.looked.map(|l| l.open);
        if open == Some(0) {
            let mut a = lock(&self.asked);
            *a = Asked::default();
            return a.wait(MISSED_EVERY);
        }
        let new = open.is_some() && was.open != open;
        if !new && !due {
            return;
        }
        let asked = self.sys.index(false);
        let mut a = lock(&self.asked);
        match asked {
            Ok(true) => {
                a.tries = if new { 1 } else { was.tries + 1 };
                a.open = open;
                let wait = (MISSED_EVERY * (1 << (a.tries - 1).min(5))).min(MISSED_LAST);
                a.wait(wait);
                if let Some(n) = open.filter(|_| new) {
                    eprintln!("alpd: smart search: {n} photos were left out and are looked at now");
                }
            }
            Ok(false) => a.wait(MISSED_SOON),
            Err(e) => {
                eprintln!("alpd: smart search: photos left out were not asked for: {e}");
                a.wait(MISSED_SOON);
            }
        }
    }

    /// The person's stop holds, also after the photo service forgot it.
    fn keep_scan(&self, s: &Seen) {
        let Some(w) = s.waiting else { return };
        let r = match scan(self.sys.as_ref()) {
            Scan::Stopped if !w.paused => self.sys.pause(true),
            Scan::Start => go_on(self.sys.as_ref()),
            Scan::Goes if w.paused => self.sys.pause(false),
            _ => return,
        };
        if let Err(e) = r {
            eprintln!("alpd: smart search: the scan was not stopped or started: {e}");
        }
    }

    /// The tick may try again now: a failure, and its wait is past. Clears the failure when it may.
    fn may_retry(&self) -> bool {
        let mut r = lock(&self.retry);
        let due = r.at.is_some_and(|at| at.elapsed() >= r.wait());
        if due {
            r.tries += 1;
            r.at = None;
            *lock(&self.failed) = None;
        }
        due
    }

    pub fn live() -> &'static Ml {
        &LIVE
    }

    /// `ml/<route>`, signed in and with the index open (live_api).
    /// `rating`: the hardware rating, `None` until the check at start is
    /// done; `memory`: MemTotal in bytes.
    pub fn handle(
        &self,
        route: &str,
        req: &Request,
        rating: Option<u8>,
        memory: u64,
        bin_present: bool,
    ) -> Result<Response, Fail> {
        let post = req.method == "POST";
        let get = req.method == "GET";
        let model = model_here(self.sys.as_ref(), rating, memory, bin_present);
        match route {
            "status" if get => Ok(Response::json(200, &self.status_json(model.as_ref()))),
            "scan/stop" | "scan/start" if post => {
                body_ok(req)?;
                self.set_scan(route == "scan/stop", rating, model)?;
                Ok(Response::json(202, &self.status_json(model.as_ref())))
            }
            "on" | "off" if post => {
                body_ok(req)?;
                if !bin_present {
                    return Err(missing());
                }
                // Off needs neither: what an earlier "on" left behind goes,
                // also while the check at start still runs (audit K008-03).
                let on = match (route == "on", rating, model) {
                    (false, ..) => None,
                    (true, Some(r), Some(m)) => Some((r, m)),
                    (true, ..) => return Err(unavailable()),
                };
                if on.is_none() {
                    self.take_to_turn_off()?;
                } else {
                    self.take()?;
                }
                // The person decided: the default never applies again. "Off"
                // that is not kept would come back on by itself.
                let mut kept = ensure_parent(CHOSEN_PATH)
                    .and_then(|()| self.sys.write(CHOSEN_PATH, &format!("{route}\n"), 0o600));
                if on.is_none() && kept.is_ok() {
                    // Forget first, so the answer and the tick see "off".
                    self.sys.remove(ENABLED_PATH);
                    if !self.sys.absent(ENABLED_PATH) {
                        kept = Err("the switch is still there".into());
                    }
                }
                if let Err(e) = kept {
                    self.working.store(false, Ordering::SeqCst);
                    return Err(not_saved(&e));
                }
                *lock(&self.failed) = None;
                *lock(&self.retry) = Retry::default();
                if let Some((r, m)) = on {
                    eprintln!(
                        "alpd: smart search: turned on from the screen ({})",
                        switch::size_name(&m)
                    );
                    self.spawn_on(r, m);
                } else {
                    eprintln!("alpd: smart search: turned off from the screen");
                    // Turning off is quick (the server restarts on its
                    // own): no line; a line still waiting for the gate ends.
                    if let Some(w) = lock(&self.held).take() {
                        w.stopped();
                    }
                    self.spawn(|sys| run_off(sys).map(|()| Outcome::Done));
                }
                Ok(Response::json(202, &self.status_json(model.as_ref())))
            }
            "status" | "on" | "off" | "scan/stop" | "scan/start" => {
                Err(Fail::new("request.method", "Method not allowed."))
            }
            _ => Err(Fail::new("request.not_found", "Not found.")),
        }
    }

    /// The switch is ours until `working` is cleared.
    fn take(&self) -> Result<(), Fail> {
        if self.working.swap(true, Ordering::SeqCst) {
            return Err(Fail::new(
                "ml.busy",
                "Smart search is being switched. Please wait a moment.",
            ));
        }
        Ok(())
    }

    /// [`Ml::take`]; turning on that waits for the photo service or its
    /// models gives up for it.
    fn take_to_turn_off(&self) -> Result<(), Fail> {
        if !self.turning_on.load(Ordering::SeqCst) {
            return self.take();
        }
        GIVE_UP.store(true, Ordering::SeqCst);
        let t = Instant::now();
        while self.working.load(Ordering::SeqCst) && t.elapsed() < GIVE_UP_WITHIN {
            std::thread::sleep(Duration::from_millis(100));
        }
        let taken = self.take();
        GIVE_UP.store(false, Ordering::SeqCst);
        taken
    }

    /// The person stops the scan, or lets it go on ("Start the scan", "Scan
    /// again now", "Try again now").
    fn set_scan(&self, stop: bool, rating: Option<u8>, model: Option<Spec>) -> Result<(), Fail> {
        self.take()?;
        eprintln!(
            "alpd: smart search: the scan was {} from the screen",
            if stop { "stopped" } else { "started" }
        );
        // Kept first: the tick tries again what the photo service misses.
        if let Err(e) = ensure_parent(SCAN_PATH).and_then(|()| {
            self.sys
                .write(SCAN_PATH, if stop { "stopped\n" } else { "start\n" }, 0o600)
        }) {
            self.working.store(false, Ordering::SeqCst);
            return Err(not_saved(&e));
        }
        let on = self.sys.read(ENABLED_PATH).is_some();
        let failed = lock(&self.failed).take().is_some();
        *lock(&self.asked) = Asked::default();
        if let (true, true, false, Some(r), Some(m)) = (on, failed, stop, rating, model) {
            *lock(&self.retry) = Retry::default();
            self.spawn_on(r, m);
            return Ok(());
        }
        self.spawn(move |sys| {
            if !on || !sys.photos_running() {
                return Ok(Outcome::PhotosNotRunning);
            }
            let told = if stop {
                sys.pause(true)
            } else {
                go_on(sys).and_then(|()| sys.index(false).map(|_| ()))
            };
            // No failure of smart search: the tick tells it again.
            if let Err(e) = told {
                eprintln!("alpd: smart search: the photo service was not told: {e}");
            }
            Ok(Outcome::Done)
        });
        Ok(())
    }

    /// Runs `f` in the background; `working` is set by the caller.
    fn spawn(&self, f: impl FnOnce(&dyn Sys) -> Result<Outcome, String> + Send + 'static) {
        let (sys, failed) = (self.sys.clone(), self.failed.clone());
        let end = self.end();
        std::thread::spawn(move || {
            let _end = end;
            match job::caught(|| f(sys.as_ref())).unwrap_or_else(|| Err(FELL.into())) {
                Ok(o) => eprintln!("alpd: smart search: {o:?}"),
                Err(e) => {
                    eprintln!("alpd: smart search: {CODE_FAILED}: {e}");
                    *lock(&failed) = Some(e);
                }
            }
        });
    }

    /// Clears `working` when it goes, however the work ends: "is being
    /// switched" must not stay for ever.
    fn end(&self) -> End {
        End {
            working: self.working.clone(),
            turning_on: self.turning_on.clone(),
            seen: self.seen.clone(),
        }
    }

    /// Turning on in the background, on the live panel (ADR 0061) as
    /// "Starting smart search": the model server starts and the photo
    /// service restarts to use it. Its look at the photos afterwards is
    /// the photo service's `smartSearch` queue, which the panel reads by
    /// itself (`live_api_work.rs`). No line while the photo service does
    /// not run: then nothing long happens now.
    fn spawn_on(&self, rating: u8, model: Spec) {
        let (sys, failed, held, retry, asked) = (
            self.sys.clone(),
            self.failed.clone(),
            self.held.clone(),
            self.retry.clone(),
            self.asked.clone(),
        );
        self.turning_on.store(true, Ordering::SeqCst);
        let end = self.end();
        std::thread::spawn(move || {
            let _end = end;
            let w = lock(&held)
                .take()
                .or_else(|| has_photos(sys.as_ref()).then(|| work::begin(Kind::SmartSearchStart)));
            if let Some(w) = &w {
                w.goes_on();
            }
            let r = job::caught(|| run_on(sys.as_ref(), rating, &model, gate()));
            match r.unwrap_or_else(|| Err(FELL.into())) {
                Ok(Outcome::Waiting(key)) => {
                    eprintln!("alpd: smart search: waiting ({key})");
                    let w = w.unwrap_or_else(|| work::begin(Kind::SmartSearchStart));
                    w.waits(Wait::GraphicsCard);
                    *lock(&held) = Some(w);
                }
                Ok(o) => {
                    eprintln!("alpd: smart search: {o:?}");
                    lock(&retry).worked();
                    // Those left out while it was off are new ones.
                    let mut a = lock(&asked);
                    *a = Asked::default();
                    a.wait(MISSED_SOON);
                    drop(a);
                    if let Some(w) = w {
                        w.done();
                    }
                }
                Err(e) => {
                    eprintln!("alpd: smart search: {CODE_FAILED}: {e}");
                    *lock(&failed) = Some(e);
                    lock(&retry).at = Some(Instant::now());
                    if let Some(w) = w {
                        w.failed();
                    }
                }
            }
        });
    }

    /// Tests: wait for the background work.
    #[cfg(test)]
    fn settle(&self) {
        let t = Instant::now();
        while self.working.load(Ordering::SeqCst) && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// `ml/status`.
    pub fn status(&self, model: Option<&Spec>) -> Status {
        self.status_seen(model, true)
    }

    /// `state.search`, for Home: the same, never waited for and looked at
    /// more rarely. Null while the index is closed.
    pub fn state_json(&self, rating: Option<u8>) -> Value {
        if !index::is_open() {
            return Value::Null;
        }
        let model = model_here(self.sys.as_ref(), rating, self.sys.memory(), available());
        serde_json::to_value(self.status_seen(model.as_ref(), false)).unwrap_or(Value::Null)
    }

    /// `GET gallery/search`: what the gallery's page says about a search.
    pub fn gallery_json(&self, rating: Option<u8>) -> Value {
        let model = model_here(self.sys.as_ref(), rating, self.sys.memory(), available());
        gallery_state(&self.status(model.as_ref()))
    }

    fn status_seen(&self, model: Option<&Spec>, now: bool) -> Status {
        let on = self.sys.read(ENABLED_PATH).is_some();
        let mut st = Status {
            available: model.is_some(),
            model: model.map(|m| switch::size_name(m).to_string()),
            on,
            phase: Phase::Off,
            wait: None,
            done: None,
            total: None,
            missing: None,
            stopped: false,
            per_hour: None,
            last_secs: None,
            hot: None,
            again_secs: None,
            ended: false,
        };
        if !on || model.is_none() {
            return st;
        }
        let seen = self.seen(now);
        st.stopped = scan(self.sys.as_ref()) == Scan::Stopped;
        if let Some(l) = seen.as_ref().and_then(|s| s.looked) {
            (st.done, st.total) = (Some(l.done), Some(l.all));
        }
        if seen.as_ref().is_some_and(|s| !s.running && s.empty) {
            st.wait = Some(NO_PHOTOS.into());
            st.phase = Phase::Waiting;
            return st;
        }
        if let Gate::Wait { key } = gate().check() {
            st.wait = Some(key);
            st.phase = Phase::Waiting;
            return st;
        }
        st.last_secs = lock(&self.pace).grew.map(|t| t.elapsed().as_secs());
        st.phase = self.phase(seen.as_ref());
        match st.phase {
            Phase::Failed => {
                st.ended = lock(&self.failed).as_deref() == Some(ENDED)
                    || seen.as_ref().is_some_and(|s| s.failed);
                let r = lock(&self.retry);
                st.again_secs = r.at.map(|t| r.wait().saturating_sub(t.elapsed()).as_secs());
            }
            Phase::Indexing => {
                st.per_hour = lock(&self.pace).per_hour();
                st.hot = crate::live_heat::slowed().map(|h| (h.part.to_string(), h.c));
            }
            Phase::Ready if !st.stopped => {
                st.missing = seen
                    .and_then(|s| s.looked)
                    .map(|l| l.all.saturating_sub(l.done))
                    .filter(|n| *n > 0);
            }
            _ => {}
        }
        st
    }

    /// On, and nothing holds it up: what it does. Not known is "starting".
    fn phase(&self, seen: Option<&Seen>) -> Phase {
        if lock(&self.failed).is_some() {
            return Phase::Failed;
        }
        let Some(s) = seen.filter(|_| !self.turning_on.load(Ordering::SeqCst)) else {
            return Phase::Starting;
        };
        if s.failed || s.health.as_ref().is_some_and(|h| h.files == Files::Bad) {
            return Phase::Failed;
        }
        if !s.healthy() || s.waiting.is_none() {
            return Phase::Starting;
        }
        // Left out, and not asked for since: that comes next.
        let open = s.looked.map(|l| l.open).filter(|n| *n > 0);
        let more = !s.idle() || (open.is_some() && open != lock(&self.asked).open);
        if more && scan(self.sys.as_ref()) != Scan::Stopped {
            Phase::Indexing
        } else {
            Phase::Ready
        }
    }

    fn status_json(&self, model: Option<&Spec>) -> Value {
        serde_json::to_value(self.status(model)).unwrap_or_else(|_| json!({"available": false}))
    }

    /// Background, every 30 s, with the index open: the default at the first
    /// start, the server following the switch and the photo service, and
    /// "on" redone after a restart (`/run` is empty then).
    pub fn tick(&self, rating: Option<u8>, memory: u64, bin_present: bool) {
        if !bin_present || !index::is_open() || self.working.load(Ordering::SeqCst) {
            return;
        }
        let model = model_here(self.sys.as_ref(), rating, memory, bin_present);
        // Only once the rating is known, so a slow hardware check never
        // decides "no switch" for good.
        if model.is_some() && self.default_on() {
            eprintln!("alpd: smart search: on by default on this computer (first start)");
        }
        let on = self.sys.read(ENABLED_PATH).is_some();
        // Waits for the graphics card: nothing to do, and nothing to write
        // every time.
        if on && matches!(gate().check(), Gate::Wait { .. }) {
            // Started just as the card went: not without it (audit K008-06).
            if self.sys.server_active() {
                self.sys.stop_server();
            }
            return;
        }
        // Nothing to look at, or nobody to ask yet: the server stays off.
        if on && !self.sys.server_active() && !has_photos(self.sys.as_ref()) {
            // Not while the switch is being used, and only if it is still on.
            if let Some(m) = &model
                && !self.working.swap(true, Ordering::SeqCst)
            {
                if self.sys.read(ENABLED_PATH).is_some()
                    && let Err(e) = get_ready(self.sys.as_ref(), m)
                {
                    eprintln!("alpd: smart search: {CODE_FAILED}: {e}");
                }
                self.working.store(false, Ordering::SeqCst);
            }
            return;
        }
        // systemd gave the model server up: it ended again and again.
        if on
            && lock(&self.failed).is_none()
            && !self.sys.server_active()
            && self.sys.server_failed()
        {
            eprintln!(
                "alpd: smart search: {CODE_FAILED}: the model server ended again and again; it is tried again later"
            );
            return self.fell(ENDED);
        }
        // Turning on failed: all of it again, a few times, later.
        // (The lock is let go first: may_retry takes it again.)
        let failed = lock(&self.failed).is_some();
        if on
            && failed
            && let (Some(r), Some(m)) = (rating, model)
            && self.may_retry()
            && !self.working.swap(true, Ordering::SeqCst)
        {
            if !self.still_on() {
                return;
            }
            eprintln!("alpd: smart search: trying to turn on again");
            return self.spawn_on(r, m);
        }
        // Turned off while the gallery came back: its settings are read now.
        if !on
            && self.sys.read(RESTART_PATH).is_some()
            && self.sys.photos_running()
            && !self.working.swap(true, Ordering::SeqCst)
        {
            if let Err(e) = restart_to_read(self.sys.as_ref()) {
                eprintln!("alpd: smart search: {CODE_FAILED}: {e}");
            }
            self.working.store(false, Ordering::SeqCst);
        }
        match next(
            on,
            model.is_some(),
            self.sys.photos_running(),
            self.sys.server_active(),
        ) {
            Tick::Nothing => {
                if on && self.sys.server_active() {
                    self.follow();
                }
            }
            Tick::Stop => {
                eprintln!(
                    "alpd: smart search: stopping the model server (switch off or no photo service)"
                );
                self.sys.stop_server();
            }
            Tick::RedoOn => {
                if lock(&self.failed).is_some() || self.working.swap(true, Ordering::SeqCst) {
                    return;
                }
                let (Some(r), Some(m)) = (rating, model) else {
                    self.working.store(false, Ordering::SeqCst);
                    return;
                };
                if self.still_on() {
                    self.spawn_on(r, m);
                }
            }
        }
    }

    /// The tick has the switch now (`working`): was it turned off since the
    /// tick read it? Then the switch is given back (audit K008-02).
    fn still_on(&self) -> bool {
        let on = self.sys.read(ENABLED_PATH).is_some();
        if !on {
            self.working.store(false, Ordering::SeqCst);
        }
        on
    }

    /// The model server is given up for now; the tick tries it again later.
    fn fell(&self, why: &str) {
        *lock(&self.failed) = Some(why.into());
        let mut r = lock(&self.retry);
        r.at = Some(Instant::now());
        r.fell = r.at;
    }

    /// Smart search runs: a look now and then, and what follows from it.
    fn follow(&self) {
        let every = match lock(&self.seen).as_ref() {
            Some(s) if s.idle() => LOOK_IDLE,
            _ => LOOK_BUSY,
        };
        let asked = matches!(scan(self.sys.as_ref()), Scan::Start);
        if !asked
            && lock(&self.seen)
                .as_ref()
                .is_some_and(|s| s.at.elapsed() < every)
        {
            return;
        }
        self.look();
        let Some(s) = lock(&self.seen).clone() else {
            return;
        };
        // Started again by systemd, and its files cannot be used now: it does
        // not look at them again by itself.
        if let Some(h) = s.health.as_ref().filter(|h| h.files == Files::Bad) {
            let why = h.error.clone().unwrap_or_default();
            eprintln!("alpd: smart search: {CODE_FAILED}: {why}; it is tried again later");
            self.sys.stop_server();
            return self.fell(&why);
        }
        self.keep_scan(&s);
        if scan(self.sys.as_ref()) == Scan::Goes {
            self.ask_for_missed(&s);
        }
    }

    /// The owner's default: the first time a box that can run smart search
    /// gets here, the switch goes on. `true` when it did now.
    fn default_on(&self) -> bool {
        // Looked at with the switch taken: the person may turn it off now.
        if !self.sys.absent(CHOSEN_PATH) || self.working.swap(true, Ordering::SeqCst) {
            return false;
        }
        if !self.sys.absent(CHOSEN_PATH) {
            self.working.store(false, Ordering::SeqCst);
            return false;
        }
        let r = ensure_parent(CHOSEN_PATH)
            .and_then(|()| self.sys.write(ENABLED_PATH, "on\n", 0o600))
            .and_then(|()| self.sys.write(CHOSEN_PATH, "default\n", 0o600));
        self.working.store(false, Ordering::SeqCst);
        if let Err(e) = r {
            eprintln!("alpd: smart search: the default could not be kept: {e}");
            return false;
        }
        true
    }
}

/// Clears [`Ml::working`] when it goes.
struct End {
    working: Arc<AtomicBool>,
    turning_on: Arc<AtomicBool>,
    seen: Arc<Mutex<Option<Seen>>>,
}

impl Drop for End {
    fn drop(&mut self) {
        // What was seen before is not so any more.
        *lock(&self.seen) = None;
        self.turning_on.store(false, Ordering::SeqCst);
        self.working.store(false, Ordering::SeqCst);
    }
}

fn look_into(sys: &dyn Sys, seen: &Mutex<Option<Seen>>, pace: &Mutex<Pace>, looking: &AtomicBool) {
    if let Some(s) = job::caught(|| Seen::look(sys)) {
        lock(pace).note(&s);
        *lock(seen) = Some(s);
    }
    looking.store(false, Ordering::SeqCst);
}

/// What the person wants of the scan ([`SCAN_PATH`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scan {
    Goes,
    Stopped,
    /// It goes on, and the photo service was not told yet.
    Start,
}

fn scan(sys: &dyn Sys) -> Scan {
    match sys.read(SCAN_PATH).as_deref().map(str::trim) {
        Some("stopped") => Scan::Stopped,
        Some("start") => Scan::Start,
        _ => Scan::Goes,
    }
}

/// Tells the photo service that the scan goes on.
fn go_on(sys: &dyn Sys) -> Result<(), String> {
    sys.pause(false)?;
    // Stopped by the person meanwhile: that stays, and the tick tells it.
    if scan(sys) != Scan::Stopped {
        sys.remove(SCAN_PATH);
    }
    Ok(())
}

/// How much a search can find now: "off", "none" (no photo was looked at
/// yet), "some", "all", or "unknown": then the page says nothing.
fn gallery_state(s: &Status) -> Value {
    let state = match (s.done, s.total) {
        // No switch here: nothing to turn on.
        _ if !s.available => "unknown",
        _ if !s.on => "off",
        (Some(0), Some(t)) if t > 0 => "none",
        (Some(d), Some(t)) if d < t && s.phase != Phase::Ready => "some",
        (Some(d), Some(t)) if d < t && s.stopped => "some",
        (Some(_), Some(_)) => "all",
        _ => "unknown",
    };
    json!({
        "state": state,
        "done": s.done,
        "total": s.total,
        // Photos are being looked at, or soon: only then "in a few minutes".
        "soon": matches!(s.phase, Phase::Starting | Phase::Indexing),
        "stopped": s.stopped,
        "failed": s.phase == Phase::Failed,
    })
}

/// The tick's rule.
#[derive(Debug, PartialEq, Eq)]
pub enum Tick {
    Nothing,
    Stop,
    RedoOn,
}

/// The switch (`on`) is the only thing that starts the server, and only
/// while the photo service runs.
pub fn next(on: bool, box_can: bool, photos: bool, server: bool) -> Tick {
    match (on && box_can, photos, server) {
        (true, true, false) => Tick::RedoOn,
        (true, false, true) | (false, _, true) => Tick::Stop,
        _ => Tick::Nothing,
    }
}

/// How a run of "on" ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// The gate said wait; the switch is remembered.
    Waiting(String),
    /// The photo service does not run: the switch, the env file and the
    /// settings are written; the tick finishes once it runs.
    PhotosNotRunning,
    /// The photo service does not answer yet, or holds no photo: only the
    /// switch is remembered; the tick goes on once there is one.
    NoPhotos,
}

/// Why it failed, when systemd gave the model server up.
const ENDED: &str = "the model server ended again and again";
/// The line under the switch while [`Outcome::NoPhotos`] holds.
const NO_PHOTOS: &str = "search3.wait.photos";

/// Its restart failed: it still runs with older settings than the file's.
const RESTART_PATH: &str = "/run/alp/ml-restart-photos";

/// Writes the settings; `true` when the photo service must restart to read
/// them, also when an earlier restart for that failed.
fn settings_new(sys: &dyn Sys, model: Option<&Spec>) -> Result<bool, String> {
    Ok(write_settings(sys, model)? || sys.read(RESTART_PATH).is_some())
}

fn restart_to_read(sys: &dyn Sys) -> Result<(), String> {
    if sys.restart_photos() {
        sys.remove(RESTART_PATH);
        return Ok(());
    }
    sys.write(RESTART_PATH, "", 0o600)?;
    Err("the photo service was not restarted".into())
}

/// The settings changed and the photo service is not restarted now. One that
/// does not run reads them when it starts; one that brings the gallery back
/// may go on running afterwards, so its restart is noted for then.
fn read_after_restore(sys: &dyn Sys) -> Result<(), String> {
    if sys.restoring() {
        return sys.write(RESTART_PATH, "", 0o600);
    }
    sys.remove(RESTART_PATH);
    Ok(())
}

/// While the gallery is empty, the photo service gets its settings for
/// smart search (once; it restarts to read them). Done later, that restart
/// would cut off a phone that is sending its first photos.
fn get_ready(sys: &dyn Sys, model: &Spec) -> Result<(), String> {
    if sys.photos_running() && sys.photos_kept() == Some(0) && settings_new(sys, Some(model))? {
        restart_to_read(sys)?;
    }
    Ok(())
}

fn has_photos(sys: &dyn Sys) -> bool {
    sys.photos_running() && sys.photos_kept().is_some_and(|n| n > 0)
}

/// The model for this box, `None` when it cannot run smart search (or
/// the image has no `alp-ml`).
pub fn model_for(rating: Option<u8>, memory: u64, bin_present: bool) -> Option<Spec> {
    if !bin_present {
        return None;
    }
    models::for_box(rating?, memory)
}

/// The model this computer works with: the one that looked at the photos so
/// far, as long as it can ([`models::keep`]).
fn model_here(sys: &dyn Sys, rating: Option<u8>, memory: u64, bin_present: bool) -> Option<Spec> {
    let last = sys.read(MODEL_PATH);
    model_for(rating, memory, bin_present)
        .map(|m| models::keep(m, last.as_deref().map(str::trim), memory))
}

/// The same for the graphics card's side (`live_api_gpu.rs`).
pub fn this_computers_model(rating: Option<u8>) -> Option<Spec> {
    model_here(&Real, rating, memory(), available())
}

/// MemTotal of this computer, in bytes (0 when unreadable).
pub fn memory() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|t| models::mem_total(&t))
        .unwrap_or(0)
}

/// Carries out `plan_on`, step by step; stops at the first that fails.
pub fn run_on(
    sys: &dyn Sys,
    rating: u8,
    model: &Spec,
    gate: &dyn StartGate,
) -> Result<Outcome, String> {
    let last = sys.read(MODEL_PATH).map(|s| s.trim().to_string());
    let steps = match switch::plan_on(rating, Some(model), last.as_deref(), sys.memory(), gate) {
        Plan::Unavailable => return Err("this computer cannot run smart search".into()),
        Plan::Wait { key } => {
            ensure_parent(ENABLED_PATH)?;
            sys.write(ENABLED_PATH, "on\n", 0o600)?;
            return Ok(Outcome::Waiting(key));
        }
        Plan::Steps(s) => s,
    };
    let mut changed = false;
    for step in steps {
        match step {
            Step::Remember => {
                ensure_parent(ENABLED_PATH)?;
                sys.write(ENABLED_PATH, "on\n", 0o600)?;
            }
            Step::WriteEnv(text) => {
                // A running one read the old settings when it started.
                if sys.read(ENV_PATH).is_some_and(|old| old != text) {
                    sys.stop_server();
                }
                sys.write(ENV_PATH, &text, 0o644)?;
            }
            Step::StartServer => {
                if !sys.photos_running() {
                    // Ready for the photo service's next start: it reads
                    // the settings with smart search on.
                    if settings_new(sys, Some(model))? {
                        read_after_restore(sys)?;
                    }
                    return Ok(Outcome::PhotosNotRunning);
                }
                if !has_photos(sys) {
                    get_ready(sys, model)?;
                    return Ok(Outcome::NoPhotos);
                }
                if !sys.start_server() {
                    return Err("the model server was not started".into());
                }
                // Started is not running: one that ends at once was taken
                // for a success, and every search failed (field report 0.3.4).
                sys.wait_server_ready()?;
            }
            Step::PhotoSettings { on } => {
                changed = settings_new(sys, on.then_some(model))?;
            }
            Step::RestartPhotoService => {
                if changed {
                    sys.wait_quiet();
                    restart_to_read(sys)?;
                }
            }
            Step::Index { all } => {
                if !sys.wait_photos_ready() {
                    return Err("the photo service did not answer after its restart".into());
                }
                match scan(sys) {
                    Scan::Goes => {}
                    Scan::Start => go_on(sys)?,
                    // Only a new model's look at every photo is asked for: it
                    // waits there until the scan goes on.
                    Scan::Stopped => {
                        sys.pause(true)?;
                        if !all {
                            continue;
                        }
                    }
                }
                // A run going on already is no failure: a new model emptied
                // the photo service's numbers at its restart, so it looks at
                // every photo, and the tick asks for those it leaves out.
                if !sys.index(all)? {
                    eprintln!("alpd: smart search: the photo service is looking at photos already");
                }
            }
            Step::RememberModel(name) => sys.write(MODEL_PATH, &format!("{name}\n"), 0o600)?,
            Step::StopServer | Step::Forget => {}
        }
    }
    Ok(Outcome::Done)
}

/// Carries out `plan_off`. The numbers already stored stay.
pub fn run_off(sys: &dyn Sys) -> Result<(), String> {
    let mut changed = false;
    for step in switch::plan_off() {
        match step {
            Step::Forget => sys.remove(ENABLED_PATH),
            Step::PhotoSettings { on: _ } => {
                changed = settings_new(sys, None)?;
            }
            Step::RestartPhotoService => {
                if changed && sys.photos_running() {
                    sys.wait_quiet();
                    restart_to_read(sys)?;
                } else if changed {
                    read_after_restore(sys)?;
                }
            }
            Step::StopServer => {
                sys.stop_server();
                sys.remove(ENV_PATH);
            }
            _ => {}
        }
    }
    Ok(())
}

/// Writes the photo service's settings with smart search on (`model`) or
/// off; `true` when the file changed (then the server must restart).
pub fn write_settings(sys: &dyn Sys, model: Option<&Spec>) -> Result<bool, String> {
    let shipped = sys
        .read(immich::SETTINGS_SHIPPED)
        .ok_or("the photo service's settings are missing from the image")?;
    let mut v: Value = serde_json::from_str(&shipped).map_err(|e| format!("settings: {e}"))?;
    alp_ml::immich_config::apply(&mut v, model, alp_ml::immich_config::DEFAULT_URL)?;
    let text = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())? + "\n";
    // For the next start of the computer; without it the photo service
    // only restarts once more then.
    if model.is_some() {
        let kept = immich::keep_settings(&shipped, &text);
        if sys.read(immich::SETTINGS_KEPT).as_deref() != Some(kept.as_str())
            && let Err(e) = sys.write(immich::SETTINGS_KEPT, &kept, 0o600)
        {
            eprintln!("alpd: smart search: the settings were not kept: {e}");
        }
    } else {
        sys.remove(immich::SETTINGS_KEPT);
    }
    let had = sys.read(immich::SETTINGS);
    if had.is_some_and(|had| immich::same_settings(&had, &text)) {
        return Ok(false);
    }
    sys.write(immich::SETTINGS, &text, 0o644)?;
    Ok(true)
}

/// The index folder for the switch files (the real ones only; the tests'
/// stand-in keeps no folders).
fn ensure_parent(path: &str) -> Result<(), String> {
    if cfg!(test) {
        return Ok(());
    }
    if let Some(p) = Path::new(path).parent() {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(p)
            .map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(())
}

/// Write `text` to `path` through a temporary file in the same folder.
fn write_atomic(path: &Path, text: &str, mode: u32) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let io = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(io)?;
    }
    // Two writers would take each other's file away (audit K008-09).
    static ONE: Mutex<()> = Mutex::new(());
    let _one = lock(&ONE);
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&tmp)
        .map_err(io)?;
    f.write_all(text.as_bytes()).map_err(io)?;
    f.sync_all().map_err(io)?;
    std::fs::rename(&tmp, path).map_err(io)?;
    match path.parent() {
        Some(d) => std::fs::File::open(d)
            .and_then(|d| d.sync_all())
            .map_err(io),
        None => Ok(()),
    }
}

fn body_ok(req: &Request) -> Result<(), Fail> {
    req.json()
        .map(|_| ())
        .ok_or_else(|| Fail::new("request.json", "The request is not valid JSON."))
}

fn unit_state(unit: &str) -> Option<String> {
    // Never the test machine's own systemd.
    if cfg!(test) {
        return None;
    }
    let o = std::process::Command::new("systemctl")
        .args(["show", "-p", "ActiveState", "--value", unit])
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn unit_active(unit: &str) -> bool {
    systemctl_ok(&["is-active", "--quiet", unit])
}

fn systemctl_ok(args: &[&str]) -> bool {
    // Never the test machine's own systemd.
    if cfg!(test) {
        return false;
    }
    std::process::Command::new("systemctl")
        .args(args)
        .status()
        .is_ok_and(|s| s.success())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn not_saved(e: &str) -> Fail {
    Fail::new("ml.failed", format!("This could not be saved: {e}."))
}

fn missing() -> Fail {
    Fail::new(
        "ml.missing",
        "Smart search is not part of this version of ALP-OS.",
    )
    .with_code(CODE_MISSING)
}

fn unavailable() -> Fail {
    Fail::new(
        "ml.unavailable",
        "This computer is not strong enough for smart search.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use alp_ml::models::{MEDIUM, SMALL};
    use alp_ml::switch::NoGate;
    use std::collections::HashMap;
    use std::sync::atomic::AtomicU64;

    /// A box in memory: files, the photo service, the model server.
    #[derive(Default)]
    struct Fake {
        files: Mutex<HashMap<String, String>>,
        photos: AtomicBool,
        server: AtomicBool,
        /// The gallery is empty.
        empty: AtomicBool,
        silent: AtomicBool,
        log: Mutex<Vec<String>>,
        index_fails: AtomicBool,
        /// Photos that wait in the photo service.
        left: AtomicU64,
        paused: AtomicBool,
        /// Photos that were left out, and those that never work out.
        open: AtomicU64,
        bad: AtomicU64,
        damaged: AtomicBool,
        gave_up: AtomicBool,
        restoring: AtomicBool,
        /// The model server starts and ends at once.
        server_dies: AtomicBool,
    }

    impl Fake {
        fn did(&self, s: &str) {
            lock(&self.log).push(s.to_string());
        }
        fn log(&self) -> Vec<String> {
            lock(&self.log).clone()
        }
        fn has(&self, p: &str) -> bool {
            lock(&self.files).contains_key(p)
        }
        fn new(photos: bool) -> Arc<Fake> {
            let f = Fake::default();
            f.photos.store(photos, Ordering::SeqCst);
            lock(&f.files).insert(
                immich::SETTINGS_SHIPPED.into(),
                include_str!("../../../image/extra/usr/share/alp/immich/immich.json").into(),
            );
            Arc::new(f)
        }
    }

    impl Sys for Fake {
        fn photos_running(&self) -> bool {
            self.photos.load(Ordering::SeqCst) && !self.restoring()
        }
        fn restoring(&self) -> bool {
            self.restoring.load(Ordering::SeqCst)
        }
        fn photos_kept(&self) -> Option<u64> {
            let n = u64::from(!self.empty.load(Ordering::SeqCst));
            (!self.silent.load(Ordering::SeqCst)).then_some(n)
        }
        fn wait_photos_ready(&self) -> bool {
            self.photos_running()
        }
        fn server_active(&self) -> bool {
            self.server.load(Ordering::SeqCst)
        }
        fn wait_quiet(&self) {
            self.did("quiet");
        }
        fn server_failed(&self) -> bool {
            self.gave_up.load(Ordering::SeqCst)
        }
        fn start_server(&self) -> bool {
            self.did("start");
            self.server.store(true, Ordering::SeqCst);
            true
        }
        fn stop_server(&self) {
            self.did("stop");
            self.server.store(false, Ordering::SeqCst);
        }
        fn health(&self) -> Option<Report> {
            let files = if self.damaged.load(Ordering::SeqCst) {
                Files::Bad
            } else {
                Files::Ok
            };
            self.server_active().then(|| Report {
                files,
                ..Report::default()
            })
        }
        fn wait_server_ready(&self) -> Result<(), String> {
            if self.server_dies.load(Ordering::SeqCst) {
                return Err("dead".into());
            }
            Ok(())
        }
        fn restart_photos(&self) -> bool {
            self.did("restart");
            true
        }
        fn index(&self, all: bool) -> Result<bool, String> {
            if self.index_fails.load(Ordering::SeqCst) {
                return Err("no".into());
            }
            if self.left.load(Ordering::SeqCst) > 0 && !self.paused.load(Ordering::SeqCst) {
                return Ok(false);
            }
            self.did(if all { "index all" } else { "index new" });
            self.open
                .store(self.bad.load(Ordering::SeqCst), Ordering::SeqCst);
            Ok(true)
        }
        fn waiting(&self) -> Option<Waiting> {
            (!self.silent.load(Ordering::SeqCst)).then(|| Waiting {
                photos: self.left.load(Ordering::SeqCst),
                before: 0,
                paused: self.paused.load(Ordering::SeqCst),
            })
        }
        fn looked(&self) -> Option<Looked> {
            let open = self.open.load(Ordering::SeqCst) + self.left.load(Ordering::SeqCst);
            Some(Looked {
                all: 100,
                done: 100 - open,
                open,
            })
        }
        fn pause(&self, pause: bool) -> Result<(), String> {
            self.did(if pause { "pause" } else { "resume" });
            self.paused.store(pause, Ordering::SeqCst);
            Ok(())
        }
        fn memory(&self) -> u64 {
            MEM
        }
        fn read(&self, p: &str) -> Option<String> {
            lock(&self.files).get(p).cloned()
        }
        fn write(&self, p: &str, t: &str, _: u32) -> Result<(), String> {
            lock(&self.files).insert(p.into(), t.into());
            Ok(())
        }
        fn remove(&self, p: &str) {
            lock(&self.files).remove(p);
        }
    }

    struct Waits;
    impl StartGate for Waits {
        fn check(&self) -> Gate {
            Gate::Wait {
                key: "search3.wait.gpu".into(),
            }
        }
    }

    fn settings(f: &Fake) -> Value {
        serde_json::from_str(&f.read(immich::SETTINGS).unwrap()).unwrap()
    }

    const MEM: u64 = 16_000_000_000;

    /// The live panel is shared, and a new "Starting smart search" line
    /// drops the ended one: tests that turn on take turns.
    static PANEL: Mutex<()> = Mutex::new(());

    #[test]
    fn a_failed_turn_on_is_tried_again_later() {
        let ml = Ml::new(Fake::new(true));
        let ago = |secs| Instant::now().checked_sub(Duration::from_secs(secs));
        // No failure: nothing to try again.
        assert!(!ml.may_retry());
        for wait in RETRY_AFTER {
            *lock(&ml.failed) = Some("the photo service did not answer".into());
            lock(&ml.retry).at = ago(wait.as_secs() - 10);
            assert!(!ml.may_retry(), "not before {wait:?}");
            lock(&ml.retry).at = ago(wait.as_secs() + 1);
            assert!(ml.may_retry());
            assert!(lock(&ml.failed).is_none());
        }
        // Then every day: it never stays off by itself.
        *lock(&ml.failed) = Some("no".into());
        lock(&ml.retry).at = ago(23 * 3600);
        assert!(!ml.may_retry());
        assert!(lock(&ml.failed).is_some());
        lock(&ml.retry).at = ago(24 * 3600 + 1);
        assert!(ml.may_retry());
    }

    /// The photo service tries each photo once, and counts those it could not
    /// do as done: they are counted and asked for at once, never while it is
    /// busy, and more and more rarely when asking does not help.
    #[test]
    fn photos_left_out_are_asked_for_again() {
        let f = Fake::new(true);
        let ml = Ml::new(f.clone());
        f.start_server();
        f.write(ENABLED_PATH, "on\n", 0o600).unwrap();
        lock(&f.log).clear();
        let ask = |ml: &Ml| ml.ask_for_missed(&Seen::look(f.as_ref()));
        let wait = |ml: &Ml| lock(&ml.asked).next.unwrap() - Instant::now();
        let st = |ml: &Ml| {
            ml.look();
            let s = ml.status(Some(&SMALL));
            (s.phase, s.done, s.missing)
        };
        f.left.store(3, Ordering::SeqCst);
        ask(&ml);
        assert!(f.log().is_empty());
        assert!(wait(&ml) <= MISSED_SOON);
        // The model server was gone for a moment: ten photos were left out,
        // two of them for good. Not "ready".
        f.left.store(0, Ordering::SeqCst);
        f.open.store(10, Ordering::SeqCst);
        f.bad.store(2, Ordering::SeqCst);
        assert_eq!(st(&ml), (Phase::Indexing, Some(90), None));
        ask(&ml);
        assert_eq!(f.log(), ["index new"], "at once, although it is not time");
        // Two are left: other ones than before, so once more.
        assert_eq!(st(&ml), (Phase::Indexing, Some(98), None));
        ask(&ml);
        ask(&ml);
        assert_eq!(f.log(), ["index new"; 2]);
        assert_eq!(st(&ml), (Phase::Ready, Some(98), Some(2)));
        assert!(wait(&ml) > MISSED_SOON && wait(&ml) <= MISSED_EVERY);
        for _ in 0..8 {
            lock(&ml.asked).next = None;
            ask(&ml);
        }
        assert!(wait(&ml) > MISSED_LAST / 2 && wait(&ml) <= MISSED_LAST);
        // Not to a model server that does not answer, or has bad files.
        lock(&f.log).clear();
        f.damaged.store(true, Ordering::SeqCst);
        lock(&ml.asked).next = None;
        ask(&ml);
        assert_eq!(st(&ml).0, Phase::Failed);
        f.server.store(false, Ordering::SeqCst);
        lock(&ml.asked).next = None;
        ask(&ml);
        assert!(f.log().is_empty());
        // Every photo can be searched: nothing to ask for.
        f.damaged.store(false, Ordering::SeqCst);
        f.server.store(true, Ordering::SeqCst);
        f.open.store(0, Ordering::SeqCst);
        ask(&ml);
        assert!(f.log().is_empty());
        assert_eq!(st(&ml), (Phase::Ready, Some(100), None));
    }

    /// The person's stop: search goes on, nothing asks for photos, and it
    /// holds when the photo service forgets it.
    #[test]
    fn the_scan_stops_and_goes_on() {
        let _turn = lock(&PANEL);
        let f = Fake::new(true);
        let ml = Ml::new(f.clone());
        run_on(f.as_ref(), 5, &SMALL, &NoGate).unwrap();
        f.left.store(7, Ordering::SeqCst);
        lock(&f.log).clear();
        let press = |route: &str| {
            let r = ml.handle(route, &req("POST", "{}"), Some(5), MEM, true);
            ml.settle();
            json_of(r.unwrap())
        };
        assert_eq!(press("scan/stop")["stopped"], true);
        assert_eq!(f.log(), ["pause"]);
        let st = ml.status(Some(&SMALL));
        assert_eq!((st.phase, st.stopped), (Phase::Ready, true));
        assert_eq!((st.done, st.total), (Some(93), Some(100)));
        // The photo service started again without it.
        f.paused.store(false, Ordering::SeqCst);
        ml.follow();
        assert_eq!(f.log(), ["pause"], "it looks only now and then");
        *lock(&ml.seen) = None;
        ml.follow();
        assert_eq!(f.log(), ["pause"; 2]);
        // On again after a restart of the computer: still stopped.
        lock(&f.log).clear();
        run_on(f.as_ref(), 5, &SMALL, &NoGate).unwrap();
        assert_eq!(f.log(), ["start", "pause"]);
        // A new model needs all of them, once the scan goes on.
        lock(&f.log).clear();
        run_on(f.as_ref(), 8, &MEDIUM, &NoGate).unwrap();
        assert_eq!(
            f.log(),
            ["stop", "start", "quiet", "restart", "pause", "index all"]
        );
        lock(&f.log).clear();
        press("scan/start");
        assert_eq!(f.log(), ["resume"]);
        assert!(!f.has(SCAN_PATH));
        let st = ml.status(Some(&SMALL));
        assert_eq!((st.phase, st.stopped), (Phase::Indexing, false));
        // "Try again now" after a failure turns it on again.
        lock(&f.log).clear();
        *lock(&ml.failed) = Some("no".into());
        press("scan/start");
        assert!(f.log().contains(&"start".to_string()));
        assert!(lock(&ml.failed).is_none());
        // Off: only the wish is kept.
        run_off(f.as_ref()).unwrap();
        lock(&f.log).clear();
        press("scan/stop");
        assert!(f.log().is_empty());
        assert_eq!(scan(f.as_ref()), Scan::Stopped);
    }

    /// "Ready" is only said when it is known.
    #[test]
    fn what_is_not_known_is_starting() {
        let f = Fake::new(true);
        let ml = Ml::new(f.clone());
        run_on(f.as_ref(), 5, &SMALL, &NoGate).unwrap();
        ml.look();
        assert_eq!(ml.status(Some(&SMALL)).phase, Phase::Ready);
        f.silent.store(true, Ordering::SeqCst);
        ml.look();
        let st = ml.status(Some(&SMALL));
        assert_eq!((st.phase, st.done), (Phase::Starting, None));
    }

    #[test]
    fn the_gallery_says_how_much_was_searched() {
        let f = Fake::new(true);
        let ml = Ml::new(f.clone());
        let mut st = ml.status(Some(&SMALL));
        let s = |st: &Status| gallery_state(st)["state"].as_str().unwrap().to_string();
        assert_eq!(s(&st), "off");
        (st.on, st.phase) = (true, Phase::Starting);
        assert_eq!(s(&st), "unknown");
        (st.done, st.total) = (Some(0), Some(9));
        assert_eq!(s(&st), "none");
        (st.done, st.phase) = (Some(4), Phase::Indexing);
        assert_eq!(s(&st), "some");
        assert_eq!(gallery_state(&st)["soon"], true);
        // Those left never work out: nothing more comes.
        st.phase = Phase::Ready;
        assert_eq!(s(&st), "all");
        st.stopped = true;
        assert_eq!(s(&st), "some");
        st.available = false;
        assert_eq!(s(&st), "unknown");
    }

    /// The rating moves by one with a disk that is plugged in: no reason to
    /// throw away what was looked at.
    #[test]
    fn the_model_stays_when_the_rating_moves() {
        let f = Fake::new(true);
        let name = |rating| {
            model_here(f.as_ref(), Some(rating), MEM, true)
                .unwrap()
                .immich_name
        };
        assert_eq!(name(7), MEDIUM.immich_name);
        run_on(f.as_ref(), 6, &SMALL, &NoGate).unwrap();
        assert_eq!(name(7), SMALL.immich_name);
        assert!(model_here(f.as_ref(), Some(3), MEM, true).is_none());
    }

    /// It checks its files once: a server that runs on with bad ones would
    /// never be tried again.
    #[test]
    fn a_server_with_bad_files_is_stopped_and_tried_later() {
        let f = Fake::new(true);
        f.server.store(true, Ordering::SeqCst);
        f.damaged.store(true, Ordering::SeqCst);
        let ml = Ml::new(f.clone());
        ml.follow();
        assert_eq!(f.log(), ["stop"]);
        assert!(lock(&ml.failed).is_some() && lock(&ml.retry).at.is_some());
    }

    #[test]
    fn a_stop_that_comes_while_the_scan_is_started_stays() {
        let f = Fake::new(true);
        f.write(SCAN_PATH, "start\n", 0o600).unwrap();
        go_on(f.as_ref()).unwrap();
        assert!(!f.has(SCAN_PATH));
        f.write(SCAN_PATH, "stopped\n", 0o600).unwrap();
        go_on(f.as_ref()).unwrap();
        assert!(scan(f.as_ref()) == Scan::Stopped);
    }

    /// Started, ended, started, ended: the waits grow all the same.
    #[test]
    fn a_server_that_ends_again_and_again_is_tried_less_and_less() {
        let mut r = Retry::default();
        let now = Instant::now();
        for wait in RETRY_AFTER {
            (r.at, r.fell) = (Some(now), Some(now));
            assert_eq!(r.wait(), wait);
            r.tries += 1;
            r.worked();
        }
        assert_eq!(r.wait(), RETRY_AFTER[5]);
        // A failure of another kind begins anew after a success.
        r = Retry {
            tries: 3,
            at: Some(now),
            fell: None,
        };
        r.worked();
        assert_eq!((r.tries, r.at), (0, None));
        let unit = include_str!("../../../image/ml/alp-ml.service");
        assert!(unit.contains("\nStartLimitBurst=5\n"));
    }

    #[test]
    fn the_speed_is_what_was_counted_lately() {
        let mut p = Pace::default();
        let t = Instant::now();
        let seen = |min: u64, done: u64, photos: u64| Seen {
            at: t + Duration::from_secs(min * 60),
            took: Duration::ZERO,
            running: true,
            failed: false,
            empty: false,
            health: None,
            waiting: Some(Waiting {
                photos,
                ..Waiting::default()
            }),
            looked: Some(Looked {
                all: 900,
                done,
                open: 0,
            }),
        };
        p.note(&seen(0, 100, 9));
        p.note(&seen(2, 120, 9));
        assert_eq!(p.per_hour(), None, "too early to tell");
        p.note(&seen(30, 400, 9));
        assert_eq!(p.per_hour(), Some(600));
        assert_eq!(p.grew, Some(t + Duration::from_secs(1800)));
        // Only the last hour counts; no work is no speed.
        p.note(&seen(90, 500, 9));
        assert_eq!(p.per_hour(), Some(100));
        p.note(&seen(95, 500, 0));
        assert_eq!(p.per_hour(), None);
    }

    /// The photo service was busy with the first photos: turning on was a
    /// failure, and after three of them search stayed off.
    #[test]
    fn a_busy_photo_service_is_no_failure_and_says_how_far_it_is() {
        let f = Fake::new(true);
        f.left.store(1, Ordering::SeqCst);
        assert_eq!(run_on(f.as_ref(), 5, &SMALL, &NoGate), Ok(Outcome::Done));
        assert!(f.has(MODEL_PATH) && f.has(ENABLED_PATH));
        // Right only while the models' numbers differ in length: the photo
        // service empties its table for another length, not for another name.
        assert_ne!(SMALL.dims, MEDIUM.dims);
        let st = Ml::new(f).status(Some(&SMALL));
        assert_eq!(
            (st.phase, st.done, st.total),
            (Phase::Indexing, Some(99), Some(100))
        );
    }

    #[test]
    fn on_starts_the_server_then_the_photo_service_uses_it() {
        let f = Fake::new(true);
        assert_eq!(run_on(f.as_ref(), 5, &SMALL, &NoGate), Ok(Outcome::Done));
        assert_eq!(f.log(), ["start", "quiet", "restart", "index new"]);
        assert_eq!(
            f.read(ENV_PATH).unwrap(),
            "ALP_ML_RATING=5\nALP_ML_MODEL=ViT-B-16-SigLIP2__webli\nALP_ML_TEXT_ARGS=--keep-text\n"
        );
        assert!(f.has(ENABLED_PATH));
        assert_eq!(f.read(MODEL_PATH).unwrap().trim(), SMALL.immich_name);
        let s = settings(&f);
        assert_eq!(s["machineLearning"]["enabled"], true);
        assert_eq!(s["machineLearning"]["clip"]["modelName"], SMALL.immich_name);
        assert_eq!(s["machineLearning"]["urls"][0], "http://127.0.0.1:3003");
        // Faces stay alp-faces' job.
        assert_eq!(s["machineLearning"]["facialRecognition"]["enabled"], false);
        // Again (a restart of alpd): same settings, no new restart of the
        // photo service, only the photos not done yet.
        lock(&f.log).clear();
        run_on(f.as_ref(), 5, &SMALL, &NoGate).unwrap();
        assert_eq!(f.log(), ["start", "index new"]);
        // A restart of the computer: the photo service starts with the kept
        // settings, which are these, so it is not restarted either.
        let kept: Value = serde_json::from_str(&f.read(immich::SETTINGS_KEPT).unwrap()).unwrap();
        assert_eq!(
            kept["settings"].as_str(),
            f.read(immich::SETTINGS).as_deref()
        );
        assert_eq!(
            kept["from"].as_str(),
            f.read(immich::SETTINGS_SHIPPED).as_deref()
        );
        assert_eq!(immich::SMART_SEARCH_ON, ENABLED_PATH);
        // A new model (rating 8, enough memory): everything again.
        lock(&f.log).clear();
        run_on(f.as_ref(), 8, &MEDIUM, &NoGate).unwrap();
        assert_eq!(f.log(), ["stop", "start", "quiet", "restart", "index all"]);
    }

    /// Field report 0.3.4: the server ended at once, and "on" was a success.
    #[test]
    fn a_server_that_does_not_answer_is_a_failure() {
        let f = Fake::new(true);
        f.server_dies.store(true, Ordering::SeqCst);
        assert!(run_on(f.as_ref(), 5, &SMALL, &NoGate).is_err());
        // The photo service is not told to use it.
        assert_eq!(f.log(), ["start"]);
        assert!(!f.has(immich::SETTINGS) && !f.has(MODEL_PATH));
        // What the unit hands over is what the server takes: it cannot read
        // the memory there to choose by itself.
        let unit = include_str!("../../../image/ml/alp-ml.service");
        assert!(unit.contains("ProcSubset=pid") && unit.contains("--model ${ALP_ML_MODEL}"));
        assert!(!unit.contains("--rating"));
    }

    #[test]
    fn nothing_starts_without_the_photo_service_or_while_the_gate_waits() {
        let f = Fake::new(false);
        assert_eq!(
            run_on(f.as_ref(), 5, &SMALL, &NoGate),
            Ok(Outcome::PhotosNotRunning)
        );
        assert!(f.log().is_empty(), "{:?}", f.log());
        // Ready for its next start.
        assert!(f.has(ENABLED_PATH) && f.has(ENV_PATH));
        assert_eq!(settings(&f)["machineLearning"]["enabled"], true);
        let g = Fake::new(true);
        assert_eq!(
            run_on(g.as_ref(), 5, &SMALL, &Waits),
            Ok(Outcome::Waiting("search3.wait.gpu".into()))
        );
        assert!(g.log().is_empty() && g.has(ENABLED_PATH) && !g.has(ENV_PATH));
    }

    /// Field report 0.3.3: an empty gallery, or a photo service that is
    /// still starting, starts nothing, however it is asked.
    #[test]
    fn nothing_starts_before_the_first_photo() {
        let _turn = lock(&PANEL);
        for silent in [false, true] {
            let f = Fake::new(true);
            f.empty.store(!silent, Ordering::SeqCst);
            f.silent.store(silent, Ordering::SeqCst);
            assert_eq!(
                run_on(f.as_ref(), 5, &SMALL, &NoGate),
                Ok(Outcome::NoPhotos)
            );
            let ml = Ml::new(f.clone());
            let before = panel("smart_search_start").len();
            ml.handle("on", &req("POST", "{}"), Some(5), MEM, true)
                .unwrap();
            ml.settle();
            // The model server stays off. An empty gallery gets its settings
            // once; a silent one is left alone.
            let ready: &[&str] = if silent { &[] } else { &["restart"] };
            assert_eq!(f.log(), ready);
            assert_eq!(panel("smart_search_start").len(), before);
            let st = ml.status(Some(&SMALL));
            // Still starting is not "no photos".
            let (phase, wait) = if silent {
                (Phase::Starting, None)
            } else {
                (Phase::Waiting, Some(NO_PHOTOS))
            };
            assert_eq!((st.on, st.phase, st.wait.as_deref()), (true, phase, wait));
            // The first photo is there: the server starts, and a phone that
            // is sending photos is not cut off by a restart.
            lock(&f.log).clear();
            f.empty.store(false, Ordering::SeqCst);
            f.silent.store(false, Ordering::SeqCst);
            assert_eq!(run_on(f.as_ref(), 5, &SMALL, &NoGate), Ok(Outcome::Done));
            let all: &[&str] = if silent {
                &["start", "quiet", "restart", "index new"]
            } else {
                &["start", "index new"]
            };
            assert_eq!(f.log(), all);
        }
        let texts = include_str!("../../../ui/live/i18n/en.json");
        assert!(texts.contains(&format!("\"{NO_PHOTOS}\"")));
    }

    /// A restart that failed is asked for again, though the settings are
    /// written by then.
    #[test]
    fn a_failed_restart_of_the_photo_service_is_tried_again() {
        let f = Fake::new(true);
        f.empty.store(true, Ordering::SeqCst);
        f.write(RESTART_PATH, "", 0o600).unwrap();
        write_settings(f.as_ref(), Some(&SMALL)).unwrap();
        get_ready(f.as_ref(), &SMALL).unwrap();
        assert_eq!(f.log(), ["restart"]);
        get_ready(f.as_ref(), &SMALL).unwrap();
        assert_eq!(f.log(), ["restart"], "once is enough");
    }

    /// Switched while the gallery is brought back: the photo service is left
    /// alone, and reads the settings once that is over, also when it was not
    /// restarted by the restore itself.
    #[test]
    fn a_switch_during_a_restore_is_read_after_it() {
        let f = Fake::new(true);
        f.restoring.store(true, Ordering::SeqCst);
        assert_eq!(
            run_on(f.as_ref(), 5, &SMALL, &NoGate),
            Ok(Outcome::PhotosNotRunning)
        );
        assert!(f.log().is_empty() && f.has(RESTART_PATH));
        f.restoring.store(false, Ordering::SeqCst);
        run_on(f.as_ref(), 5, &SMALL, &NoGate).unwrap();
        assert!(f.log().contains(&"restart".to_string()) && !f.has(RESTART_PATH));
        lock(&f.log).clear();
        f.restoring.store(true, Ordering::SeqCst);
        run_off(f.as_ref()).unwrap();
        assert!(!f.log().contains(&"restart".to_string()) && f.has(RESTART_PATH));
        // One that does not run at all needs no note.
        let f = Fake::new(false);
        run_on(f.as_ref(), 5, &SMALL, &NoGate).unwrap();
        assert!(!f.has(RESTART_PATH));
    }

    #[test]
    fn off_forgets_turns_the_photo_service_settings_off_and_stops() {
        let f = Fake::new(true);
        run_on(f.as_ref(), 5, &SMALL, &NoGate).unwrap();
        lock(&f.log).clear();
        run_off(f.as_ref()).unwrap();
        assert_eq!(f.log(), ["quiet", "restart", "stop"]);
        assert!(!f.has(ENABLED_PATH) && !f.has(ENV_PATH));
        assert_eq!(settings(&f)["machineLearning"]["enabled"], false);
        assert_eq!(settings(&f)["machineLearning"]["clip"]["enabled"], false);
        // The next start of the computer begins with it off as well.
        assert!(!f.has(immich::SETTINGS_KEPT));
        // The model is remembered, so turning on again indexes only new photos.
        assert!(f.has(MODEL_PATH));
    }

    #[test]
    fn the_tick_follows_the_switch_and_the_photo_service() {
        assert_eq!(next(false, true, true, false), Tick::Nothing);
        assert_eq!(next(true, true, true, false), Tick::RedoOn);
        assert_eq!(next(true, true, true, true), Tick::Nothing);
        // The photo service stopped, or the switch is off: stop the server.
        assert_eq!(next(true, true, false, true), Tick::Stop);
        assert_eq!(next(false, true, true, true), Tick::Stop);
        // A weak box: never.
        assert_eq!(next(true, false, true, false), Tick::Nothing);
        assert_eq!(next(true, true, false, false), Tick::Nothing);
    }

    #[test]
    fn on_by_default_once_where_the_box_can_and_off_stays_off() {
        let _turn = lock(&PANEL);
        let f = Fake::new(true);
        let ml = Ml::new(f.clone());
        // Once: the first time.
        assert!(ml.default_on());
        assert!(f.has(ENABLED_PATH));
        assert_eq!(f.read(CHOSEN_PATH).unwrap(), "default\n");
        assert!(!ml.default_on());
        // The person turns it off: the default never comes back.
        ml.handle("off", &req("POST", "{}"), Some(5), MEM, true)
            .unwrap();
        ml.settle();
        assert!(!f.has(ENABLED_PATH));
        assert_eq!(f.read(CHOSEN_PATH).unwrap(), "off\n");
        assert!(!ml.default_on() && !f.has(ENABLED_PATH));
        // Off also with no rating yet: what runs is stopped, its settings go
        // (audit K008-03). A switch turned off meanwhile is not taken up.
        f.write(ENABLED_PATH, "on\n", 0o600).unwrap();
        f.start_server();
        ml.handle("off", &req("POST", "{}"), None, MEM, true)
            .unwrap();
        ml.settle();
        assert!(!f.server_active() && !f.has(ENABLED_PATH));
        ml.working.store(true, Ordering::SeqCst);
        assert!(!ml.still_on() && !ml.working.load(Ordering::SeqCst));
        // A weak box (rating 3) or an unknown rating never gets the default:
        // the tick decides only with a model (checked in `tick`).
        assert!(model_for(Some(3), MEM, true).is_none());
        assert!(model_for(None, MEM, true).is_none());
        assert!(model_for(Some(8), MEM, false).is_none());
        assert!(model_for(Some(4), MEM, true).is_some());
        // The source applies the default only with a model.
        let src = include_str!("live_ml.rs");
        assert!(src.contains("if model.is_some() && self.default_on()"));
        // Turning on restarts the photo service: never during a restore.
        assert!(src.contains("unit_active(immich::UNIT) && !immich_restore::pending()\n"));
    }

    fn req(method: &str, body: &str) -> Request {
        Request {
            method: method.into(),
            body: body.as_bytes().to_vec().into(),
            ..Request::default()
        }
    }

    fn json_of(r: Response) -> Value {
        serde_json::from_slice(&r.body).unwrap()
    }

    #[test]
    fn status_on_and_off_through_the_calls() {
        let _turn = lock(&PANEL);
        let f = Fake::new(true);
        let ml = Ml::new(f.clone());
        let st = |ml: &Ml| {
            json_of(
                ml.handle("status", &req("GET", ""), Some(5), MEM, true)
                    .unwrap(),
            )
        };
        let s = st(&ml);
        assert_eq!(
            (&s["available"], &s["on"], &s["phase"], &s["model"]),
            (&json!(true), &json!(false), &json!("off"), &json!("small"))
        );
        let r = ml
            .handle("on", &req("POST", "{}"), Some(5), MEM, true)
            .unwrap();
        assert_eq!(r.status, 202);
        ml.settle();
        let s = st(&ml);
        assert_eq!((&s["on"], &s["phase"]), (&json!(true), &json!("ready")));
        assert_eq!(f.read(CHOSEN_PATH).unwrap(), "on\n");
        ml.handle("off", &req("POST", "{}"), Some(5), MEM, true)
            .unwrap();
        // Off at once in the answer, the rest in the background.
        assert_eq!(st(&ml)["on"], false);
        ml.settle();
        assert!(!f.server_active());
        // A failed step shows as failed until the next switch.
        f.index_fails.store(true, Ordering::SeqCst);
        ml.handle("on", &req("POST", "{}"), Some(5), MEM, true)
            .unwrap();
        ml.settle();
        assert_eq!(st(&ml)["phase"], "failed");
    }

    #[test]
    fn weak_boxes_and_images_without_alp_ml_get_no_switch() {
        let _turn = lock(&PANEL);
        let f = Fake::new(true);
        let ml = Ml::new(f.clone());
        let ask = |route: &str, m: &str, rating: Option<u8>, mem: u64, bin: bool| {
            ml.handle(route, &req(m, "{}"), rating, mem, bin)
        };
        for (rating, mem) in [(Some(3), MEM), (Some(8), 2_000_000_000), (None, MEM)] {
            let st = json_of(ask("status", "GET", rating, mem, true).unwrap());
            assert_eq!(st["available"], false, "{rating:?} {mem}");
        }
        assert_eq!(
            ask("on", "POST", Some(3), MEM, true).unwrap_err().key,
            "ml.unavailable"
        );
        let e = ask("on", "POST", Some(8), MEM, false).unwrap_err();
        assert_eq!((e.key, e.code), ("ml.missing", Some(CODE_MISSING)));
        assert_eq!(
            ask("on", "GET", Some(8), MEM, true).unwrap_err().key,
            "request.method"
        );
        assert_eq!(
            ask("reindex", "POST", Some(8), MEM, true).unwrap_err().key,
            "request.not_found"
        );
        assert_eq!(
            ask("on", "POST", Some(8), MEM, true)
                .map(|_| ())
                .err()
                .map(|e| e.key),
            None
        );
        ml.settle();
    }

    /// The panel's lines of this kind, as `state.work` shows them.
    fn panel(kind: &str) -> Vec<Value> {
        work::json(&[])
            .as_array()
            .unwrap()
            .iter()
            .filter(|l| l["kind"] == kind)
            .cloned()
            .collect()
    }

    #[test]
    fn turning_on_is_on_the_live_panel_and_says_when_it_failed() {
        let _turn = lock(&PANEL);
        // Only this test reports this kind; the board is shared.
        let f = Fake::new(true);
        f.index_fails.store(true, Ordering::SeqCst);
        let ml = Ml::new(f.clone());
        ml.handle("on", &req("POST", "{}"), Some(5), MEM, true)
            .unwrap();
        ml.settle();
        let l = panel("smart_search_start");
        assert!(
            l.iter().any(|l| l["state"] == "failed"),
            "a failed start stays visible as failed: {l:?}"
        );
        // No photo service: nothing long happens now, so no new line.
        let before = panel("smart_search_start").len();
        let g = Fake::new(false);
        let ml = Ml::new(g.clone());
        ml.handle("on", &req("POST", "{}"), Some(5), MEM, true)
            .unwrap();
        ml.settle();
        assert_eq!(panel("smart_search_start").len(), before);
        // The words "Starting smart search" exist.
        let texts = include_str!("../../../ui/live/i18n/en.json");
        assert!(texts.contains("\"work.smart_search_start\""));
    }

    #[test]
    fn the_unit_has_no_install_section() {
        let unit = include_str!("../../../image/ml/alp-ml.service");
        assert!(!unit.lines().any(|l| l.trim() == "[Install]"));
        assert!(unit.contains("ConditionPathExists=/run/alp/ml.env"));
        assert!(unit.contains(&format!("ExecStart={BIN} serve")));
        assert_eq!(ENV_PATH, "/run/alp/ml.env");
        assert_eq!(
            Path::new(CHOSEN_PATH).parent(),
            Path::new(ENABLED_PATH).parent()
        );
    }
}
