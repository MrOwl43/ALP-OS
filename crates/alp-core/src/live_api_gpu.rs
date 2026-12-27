// SPDX-License-Identifier: AGPL-3.0-or-later
//! The graphics card for smart search (ADR 0060): alpd's part. What is
//! true about the card is decided in `alp_live::gpu`; here the work is
//! started, followed and told to the screen.
//!
//! Routes (all behind the console sign-in):
//! - `POST gpu/install {password}`: download and install what the card
//!   needs, in the background;
//! - `POST gpu/remove {password}`;
//! - `POST gpu/not-now`: the note on Home goes, for this card;
//! - `POST gpu/use {processor}`: scan with the processor, or with the card;
//! - `POST gpu/retry`: try a card again that was set aside or failed;
//! - `POST gpu/picture-ok`: the picture of the new driver is right.
//!
//! `state.gpu` is `null` while there is no card.
//!
//! **Smart search** (`live_ml.rs`) waits while [`Phase::wait_key`] says so.
//! [`Live::card_sync`] tells it, and gives the model server's unit what it
//! needs to use the card, or takes it away.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alp_hw::gpu::{self as hw, Card, Needs};
use alp_live::fail::Fail;
use alp_live::gpu::install::{self, Model, Places, Source, Step};
use alp_live::gpu::{self, Checked, FILE_LIST, Kept, Now, Phase, boot};
use alp_live::work::{self, Kind, Wait, Work};
use alp_live::{index, live};
use alp_ml::card::{CHECK_PATH, Check, STATUS_PATH, Status};
use alp_ml::models::Spec;
use alp_ml::switch;
use serde_json::{Value, json};

use super::{Live, body, lock, password_field, systemctl_ok};
use crate::console::{Request, Response};
use crate::live_ml;

/// Up for this long, a start went well (`alp_live::gpu::went_well`).
const WENT_WELL: Duration = Duration::from_secs(3600);
/// How often the watch looks.
const LOOK: Duration = Duration::from_secs(3);
/// ALP-OS tries a driver for a new system version again after this long.
const REFIT_AGAIN: Duration = Duration::from_secs(3600);

/// The check of the card, in the model server's own sandbox
/// (`image/gpu/alp-ml-card-check.service`).
const CHECK_UNIT: &str = "alp-ml-card-check.service";
/// What the model server's unit gets for each maker's cards, and where.
const UNIT_PARTS: &str = "/usr/lib/alp/gpu";
const UNIT_DIRS: [&str; 2] = [
    "/run/systemd/system/alp-ml.service.d",
    "/run/systemd/system/alp-ml-card-check.service.d",
];

type Installer = fn(
    &Card,
    &Model,
    &Places,
    &dyn Fn(&str) -> Result<(), Fail>,
    &mut dyn FnMut(Step),
) -> Result<(), Fail>;

type Told = (Option<&'static str>, Option<(String, u8)>);

/// The card part of [`Live`].
pub(super) struct Cards {
    sys: PathBuf,
    places: Places,
    list: PathBuf,
    /// The search model for this computer's rating (replaced in unit
    /// tests).
    model: fn(Option<u8>) -> Option<Model>,
    /// The rating, once the check at start is done.
    rating: Mutex<Option<u8>>,
    /// Installs (replaced in unit tests).
    install: Installer,
    /// Writes the units' parts (replaced in unit tests).
    parts: fn(Option<&Card>, u8) -> Result<(), String>,
    /// Tells smart search why it waits (replaced in unit tests).
    tell: fn(Option<&'static str>),
    /// Tries the card (replaced in unit tests).
    check: fn(&Card, u8) -> Check,
    status: PathBuf,
    /// Changes of what is kept, one at a time.
    change: Mutex<()>,
    /// The install that runs, and what it does.
    step: Mutex<Option<Step>>,
    checking: AtomicBool,
    /// Since this start of alpd the driver's files were compared with the
    /// list in the index. They lie on an open partition, so what is kept
    /// there about an earlier check does not count for them.
    compared: AtomicBool,
    /// Why the last install failed.
    error: Mutex<Option<Fail>>,
    refit: Mutex<Option<Instant>>,
    /// The line "waits for the graphics card" on the live panel.
    waiting: Mutex<Option<Work>>,
    /// What smart search was told: why it waits, and whether the card is
    /// used, with which card and rating the units' parts were written.
    told: Mutex<Option<Told>>,
}

/// The rating's search model as `alp_live` installs it.
fn install_model(s: &Spec) -> Model {
    Model {
        source: Source {
            url: s.card_url(),
            size: Some(s.card.size),
            max: s.card.size,
            sha256: s.card.sha256.into(),
        },
        dir: s.dir.into(),
        file: s.card.file.into(),
    }
}

fn this_computers_model(rating: Option<u8>) -> Option<Model> {
    live_ml::this_computers_model(rating).map(|s| install_model(&s))
}

/// The lines the units need for this card, from the image to `/run`.
fn unit_parts(card: Option<&Card>, rating: u8) -> Result<(), String> {
    let part = card.map(|c| match c.needs {
        Needs::NvidiaDriver => "nvidia.conf",
        _ => "amd.conf",
    });
    for d in UNIT_DIRS {
        let to = Path::new(d).join("50-card.conf");
        let r = if let Some(p) = part {
            // The check needs the rating also while smart search is off.
            // Whole or not at all (audit K003-06).
            let new = to.with_extension("new");
            std::fs::create_dir_all(d)
                .and_then(|()| std::fs::read_to_string(Path::new(UNIT_PARTS).join(p)))
                .and_then(|t| {
                    std::fs::write(&new, format!("{t}Environment=ALP_ML_RATING={rating}\n"))
                })
                .and_then(|()| std::fs::rename(&new, &to))
        } else {
            gone(&to)
        };
        r.map_err(|e| format!("{}: {e}", to.display()))?;
    }
    if systemctl_ok(&["daemon-reload"]) {
        Ok(())
    } else {
        Err("systemd did not read the units again".into())
    }
}

/// Removes a file; one that is not there is fine.
fn gone(p: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn run_check(card: &Card, rating: u8) -> Check {
    // An answer of an earlier check is never taken for this one's
    // (audit K003-07).
    if let Err(e) = unit_parts(Some(card), rating)
        .and_then(|()| gone(Path::new(CHECK_PATH)).map_err(|e| e.to_string()))
    {
        eprintln!("alpd: graphics card: {e}");
        return Check::failed("failed", "the check could not be prepared");
    }
    // Oneshot: this returns when the check is over (its own time limit).
    let ran = systemctl_ok(&["start", CHECK_UNIT]);
    std::fs::read_to_string(CHECK_PATH)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| {
            Check::failed(
                "failed",
                if ran {
                    "the check gave no answer"
                } else {
                    "the check ended early"
                },
            )
        })
}

impl Cards {
    pub(super) fn new() -> Self {
        Self {
            sys: "/sys".into(),
            places: Places::default(),
            list: FILE_LIST.into(),
            model: this_computers_model,
            rating: Mutex::new(None),
            install: install::install,
            parts: unit_parts,
            tell: live_ml::card_changed,
            check: run_check,
            status: STATUS_PATH.into(),
            change: Mutex::new(()),
            step: Mutex::new(None),
            checking: AtomicBool::new(false),
            compared: AtomicBool::new(false),
            error: Mutex::new(None),
            refit: Mutex::new(None),
            waiting: Mutex::new(None),
            told: Mutex::new(None),
        }
    }

    fn model(&self) -> Option<Model> {
        (self.model)(*lock(&self.rating))
    }

    fn rating(&self) -> u8 {
        lock(&self.rating).unwrap_or(0)
    }

    /// The card, unless smart search cannot run on this computer at all:
    /// then a driver would be of no use.
    fn card(&self) -> Option<Card> {
        let cards = hw::cards(&self.sys);
        let card = hw::pick(&cards)?.clone();
        self.model().map(|_| card)
    }

    fn now(&self, card: &Card) -> Now {
        Now {
            installing: lock(&self.step).is_some(),
            checking: self.checking.load(Ordering::SeqCst),
            driver_on: card.driver.as_deref() == Some("nvidia"),
            model: self.model().map_or_else(String::new, |m| m.source.sha256),
            gave_up: std::fs::read_to_string(&self.status)
                .ok()
                .and_then(|t| Status::parse(&t))
                .is_some_and(|s| matches!(s, Status::Processor(_))),
        }
    }

    fn look(&self) -> (Option<Card>, Kept, Phase) {
        let card = self.card();
        let kept = Kept::load(&self.places.dir);
        let phase = match &card {
            None => Phase::NoCard,
            Some(c) => match gpu::phase(Some(c), &kept, &self.now(c)) {
                Phase::Ready
                    if c.needs == Needs::NvidiaDriver && !self.compared.load(Ordering::SeqCst) =>
                {
                    Phase::Check
                }
                p => p,
            },
        };
        (card, kept, phase)
    }

    /// Changes what is kept. Never waits: an install holds this for as long
    /// as its download takes, and a sign-in must not stand behind it.
    fn keep(&self, f: impl FnOnce(&mut Kept)) -> Result<(), Fail> {
        let _one = match self.change.try_lock() {
            Ok(g) => g,
            Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return Err(busy()),
        };
        let mut k = Kept::load(&self.places.dir);
        let before = k.clone();
        f(&mut k);
        if k == before {
            return Ok(());
        }
        k.save(&self.places.dir).map_err(not_saved)
    }

    /// What an install downloads, for the page that asks.
    fn to_download(&self, card: &Card) -> u64 {
        let driver = if card.needs == Needs::NvidiaDriver {
            install::DRIVER_ABOUT
        } else {
            0
        };
        driver + self.model().and_then(|m| m.source.size).unwrap_or(0)
    }

    fn json(&self) -> Value {
        let (card, kept, phase) = self.look();
        let Some(card) = card else {
            return Value::Null;
        };
        let step = *lock(&self.step);
        let (name, done, all) = match step {
            None => (None, None, None),
            Some(Step::Driver(d, a)) => (Some("driver"), Some(d), a.or_else(|| about(d))),
            Some(Step::Unpack) => (Some("unpack"), None, None),
            Some(Step::Model(d, a)) => (Some("model"), Some(d), a),
            Some(Step::Finish) => (Some("finish"), None, None),
        };
        let picture = boot::loaded() == Some(true);
        json!({
            "name": card.name,
            "needs_driver": card.needs == Needs::NvidiaDriver,
            "phase": phase.word(),
            "note": gpu::note(Some(&card), &kept, phase),
            "wait": phase.wait_key(),
            "processor": kept.processor,
            "installed": kept.installed.is_some() || kept.model.is_some(),
            // Nobody signed in with a password since the driver shows the
            // picture (an archive without one): the screen asks.
            "picture_ok": !(picture && kept.proven != kept.installed),
            "step": name,
            "done_bytes": done,
            "total_bytes": all,
            "download_bytes": self.to_download(&card),
            "error": lock(&self.error).as_ref().map(|e| json!({"key": e.key, "message": e.message})),
        })
    }
}

impl Live {
    pub(super) fn card_json(&self) -> Value {
        self.cards.json()
    }

    /// Tells smart search about the card when something changed. Called by
    /// the watch, and by smart search before it looks whether it may start.
    pub(super) fn card_sync(&self) -> Phase {
        let c = &self.cards;
        *lock(&c.rating) = self.rating();
        let mut told = lock(&c.told);
        let (card, _, phase) = c.look();
        let used = card.as_ref().filter(|_| phase == Phase::Ready);
        let now = (
            phase.wait_key(),
            used.map(|c| (format!("{} {}", c.slot, c.pci_id), self.cards.rating())),
        );
        if told.as_ref() != Some(&now) {
            // The check writes the unit's parts for itself.
            if !c.checking.load(Ordering::SeqCst)
                && let Err(e) = (c.parts)(used, c.rating())
            {
                // Again at the next look; until then search goes on as it
                // was told before.
                eprintln!("alpd: graphics card: {e}");
                return phase;
            }
            (c.tell)(now.0);
            *told = Some(now);
        }
        phase
    }

    /// Somebody signed in at this computer's screen: they see its picture.
    pub(super) fn card_seen(&self) {
        if let Err(e) = self.picture_right() {
            // An install that runs clears the count itself.
            eprintln!("alpd: graphics card: sign-in not noted: {}", e.message);
        }
    }

    fn picture_right(&self) -> Result<(), Fail> {
        let loaded = boot::loaded();
        self.cards.keep(|k| {
            gpu::went_well(k, loaded, true);
        })
    }

    /// Follows the card in the background: the start went well, a driver
    /// for a new system version, the check, and the lines on the panel.
    pub fn watch_card(self: &Arc<Self>) {
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let up = Instant::now();
            let mut well = false;
            loop {
                if !well && up.elapsed() >= WENT_WELL {
                    let loaded = boot::loaded();
                    // Busy or not writable: again at the next look.
                    well = me
                        .cards
                        .keep(|k| {
                            gpu::went_well(k, loaded, false);
                        })
                        .is_ok();
                }
                me.card_step();
                std::thread::sleep(LOOK);
            }
        });
    }

    /// One look of the watch. Returns the phase it leaves.
    fn card_step(self: &Arc<Self>) -> Phase {
        let phase = self.card_sync();
        let card = self.cards.card();
        let open = !self.require_index || index::is_open();
        self.card_line(phase, open && Path::new(switch::ENABLED_PATH).exists());
        let Some(card) = card else { return phase };
        // Both need the encrypted index: the list of the driver's files is
        // there, and nothing scans before it is open anyway.
        if !open {
            return phase;
        }
        match phase {
            Phase::Refit => {
                let mut again = lock(&self.cards.refit);
                if again.is_none_or(|t| t.elapsed() >= REFIT_AGAIN) && online() {
                    *again = Some(Instant::now());
                    drop(again);
                    eprintln!(
                        "alpd: graphics card: fetching what goes with this version of ALP-OS"
                    );
                    let _ = self.card_install(card);
                }
            }
            Phase::Check => self.card_check(&card),
            _ => {}
        }
        self.card_sync()
    }

    /// The live panel says that the scan waits (ADR 0061).
    fn card_line(&self, phase: Phase, wanted: bool) {
        let mut w = lock(&self.cards.waiting);
        // The install has its own line.
        let waits = wanted && phase.wait_key().is_some() && phase != Phase::Installing;
        if waits && w.is_none() {
            let new = work::begin(Kind::SmartSearch);
            new.waits(Wait::GraphicsCard);
            *w = Some(new);
        } else if !waits && let Some(old) = w.take() {
            old.stopped();
        }
    }

    /// Compares the files with the list in the index, then runs the model
    /// once on the card.
    fn card_check(&self, card: &Card) {
        let c = &self.cards;
        {
            // Under `step`, like the start of an install: never both, or the
            // files are looked at while they change (audit K003-04).
            let step = lock(&c.step);
            if step.is_some() || c.checking.swap(true, Ordering::SeqCst) {
                return;
            }
        }
        let model = c.now(card).model;
        let key = gpu::check_key(card, &model);
        let known = Kept::load(&c.places.dir)
            .check
            .is_some_and(|k| k.with == key && k.ok);
        let files = if card.needs == Needs::NvidiaDriver {
            std::fs::read_to_string(&c.list)
                .map_err(|e| format!("the list of its files: {e}"))
                .and_then(|l| install::check_files(&l, &c.places))
        } else {
            Ok(())
        };
        let r = match files {
            // Not what was installed: never used, and offered again.
            Err(e) => {
                eprintln!("alpd: graphics card: the driver's files are not right: {e}");
                *lock(&c.error) = Some(Fail::new(
                    "card.files",
                    "The driver's files changed since they were installed, so they are not used. Install the driver again.",
                ));
                c.keep(|k| {
                    k.installed = None;
                    k.check = None;
                })
            }
            // Checked at an earlier start, and its files are still right.
            Ok(()) if known => {
                c.compared.store(true, Ordering::SeqCst);
                Ok(())
            }
            Ok(()) => {
                c.compared.store(true, Ordering::SeqCst);
                let got = (c.check)(card, c.rating());
                eprintln!(
                    "alpd: graphics card check: {}",
                    serde_json::to_string(&got).unwrap_or_default()
                );
                c.keep(|k| {
                    k.check = Some(Checked {
                        with: key,
                        ok: got.ok,
                        reason: got.reason.clone(),
                    });
                })
            }
        };
        if let Err(e) = r {
            // Without a place for the answer the check would run again and
            // again.
            eprintln!("alpd: graphics card: {}", e.message);
            std::thread::sleep(Duration::from_secs(60));
        }
        c.checking.store(false, Ordering::SeqCst);
    }

    /// Starts the install in the background.
    fn card_install(self: &Arc<Self>, card: Card) -> Result<(), Fail> {
        let c = &self.cards;
        let model = c.model().ok_or_else(no_use)?;
        {
            let mut s = lock(&c.step);
            if s.is_some() {
                return Err(Fail::new(
                    "driver.busy",
                    "A driver is already being installed.",
                ));
            }
            if c.checking.load(Ordering::SeqCst) {
                return Err(busy());
            }
            *s = Some(Step::Driver(0, None));
        }
        *lock(&c.error) = None;
        c.compared.store(false, Ordering::SeqCst);
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let c = &me.cards;
            let line = work::begin(Kind::GraphicsDriver);
            let mut say = |s: Step| {
                *lock(&c.step) = Some(s);
                match s {
                    Step::Driver(d, None) if d > 0 => {
                        if let Some(a) = about(d) {
                            line.bytes(d, a);
                        }
                    }
                    Step::Driver(d, Some(a)) | Step::Model(d, Some(a)) => line.bytes(d, a),
                    _ => {}
                }
            };
            // Nothing else changes what is kept meanwhile.
            let one = lock(&c.change);
            // Kept before the driver counts as installed: a restart right
            // after it must know that this card shows the picture.
            let screen = hung_screen(&c.sys, &card.slot);
            let mut k = Kept::load(&c.places.dir);
            let noted = if screen && !k.screen {
                k.screen = true;
                k.save(&c.places.dir).map_err(not_saved)
            } else {
                Ok(())
            };
            let r = noted
                .and_then(|()| {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        (c.install)(
                            &card,
                            &model,
                            &c.places,
                            &|l| write_list(&c.list, l),
                            &mut say,
                        )
                    }))
                    .unwrap_or_else(|_| {
                        Err(Fail::new(
                            "card.failed",
                            "The driver could not be installed.",
                        ))
                    })
                })
                // Still under the same lock: installed, and the card is used.
                .and_then(|()| {
                    let mut k = Kept::load(&c.places.dir);
                    k.processor = false;
                    k.not_now = None;
                    k.save(&c.places.dir).map_err(not_saved)
                });
            drop(one);
            match r {
                Ok(()) => {
                    let _ = std::fs::remove_file(&c.status);
                    eprintln!(
                        "alpd: graphics card: ready for {} ({})",
                        card.name, card.pci_id
                    );
                    line.done();
                }
                Err(e) => {
                    eprintln!("alpd: graphics card: {}: {}", e.key, e.message);
                    *lock(&c.error) = Some(e);
                    line.failed();
                }
            }
            *lock(&c.step) = None;
        });
        Ok(())
    }

    /// The `gpu/...` routes.
    pub(super) fn card_route(
        self: &Arc<Self>,
        route: &str,
        req: &Request,
    ) -> Result<Response, Fail> {
        let c = &self.cards;
        let card = c.card().ok_or_else(no_use)?;
        let quiet = |c: &Cards| {
            if lock(&c.step).is_some() || c.checking.load(Ordering::SeqCst) {
                Err(busy())
            } else {
                Ok(())
            }
        };
        match route {
            "gpu/install" => {
                if card.needs == Needs::NotSupported {
                    return Err(no_use());
                }
                self.check_password(&password_field(req)?)?;
                self.card_install(card)?;
                return Ok(Response::json(202, &json!({})));
            }
            "gpu/remove" => {
                self.check_password(&password_field(req)?)?;
                quiet(c)?;
                // Never waits for an install that started just now, only to
                // delete what it brought (audit K003-05).
                let _one = match c.change.try_lock() {
                    Ok(g) => g,
                    Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
                    Err(std::sync::TryLockError::WouldBlock) => return Err(busy()),
                };
                quiet(c)?;
                install::remove(&c.places)?;
                // Who removed it is not asked again right away.
                let mut k = Kept::load(&c.places.dir);
                k.not_now = Some(card.pci_id.clone());
                if let Err(e) = k.save(&c.places.dir) {
                    eprintln!("alpd: graphics card: {e}");
                }
                let _ = std::fs::remove_file(&c.list);
                let _ = std::fs::remove_file(&c.status);
                *lock(&c.error) = None;
                eprintln!("alpd: graphics card: driver and model removed");
            }
            "gpu/not-now" => {
                body(req)?;
                c.keep(|k| k.not_now = Some(card.pci_id.clone()))?;
            }
            "gpu/use" => {
                let p = body(req)?["processor"].as_bool().ok_or_else(|| {
                    Fail::new("request.json", "\"processor\" must be true or false.")
                })?;
                quiet(c)?;
                c.keep(|k| k.processor = p)?;
            }
            "gpu/retry" => {
                body(req)?;
                quiet(c)?;
                let _ = std::fs::remove_file(&c.status);
                *lock(&c.error) = None;
                *lock(&c.refit) = None;
                c.keep(|k| {
                    k.set_aside = None;
                    k.starts = 0;
                    k.check = None;
                    k.processor = false;
                })?;
            }
            "gpu/picture-ok" => {
                body(req)?;
                self.picture_right()?;
            }
            _ => return Err(Fail::new("request.path", "No such call.")),
        }
        Ok(Response::json(200, &json!({})))
    }
}

/// The size of NVIDIA's package is known only as "about": the share shown
/// stays under 100 percent until it is really there.
fn about(done: u64) -> Option<u64> {
    Some(install::DRIVER_ABOUT.max(done + done / 100 + 1))
}

fn not_saved(e: impl std::fmt::Display) -> Fail {
    Fail::new("card.failed", format!("This could not be saved: {e}."))
}

fn busy() -> Fail {
    Fail::new(
        "driver.busy",
        "The graphics card is being set up. Try again when it is done.",
    )
}

/// A network with an address. Whether the internet is behind it shows in
/// the download.
fn online() -> bool {
    live::main_address(&live::ports()).is_some()
}

fn no_use() -> Fail {
    Fail::new(
        "driver.unknown",
        "This computer has no graphics card that ALP-OS can use.",
    )
}

fn write_list(to: &Path, list: &str) -> Result<(), Fail> {
    let bad = |e: std::io::Error| {
        Fail::new(
            "card.failed",
            format!("The driver could not be installed: {e}."),
        )
    };
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d).map_err(bad)?;
    }
    let part = to.with_extension("part");
    std::fs::write(&part, list).map_err(bad)?;
    std::fs::File::open(&part)
        .and_then(|f| f.sync_all())
        .map_err(bad)?;
    std::fs::rename(&part, to).map_err(bad)?;
    // The new name too must outlive a power cut (audit K003-11).
    match to.parent() {
        Some(d) => std::fs::File::open(d)
            .and_then(|f| f.sync_all())
            .map_err(bad),
        None => Ok(()),
    }
}

/// A screen hangs on this card now (`/sys/.../drm/card0/card0-HDMI-A-1/
/// status`): its driver must show the picture later.
fn hung_screen(sys: &Path, slot: &str) -> bool {
    let entries = |p: PathBuf| std::fs::read_dir(p).into_iter().flatten().flatten();
    entries(sys.join("bus/pci/devices").join(slot).join("drm"))
        .filter(|c| c.file_name().to_string_lossy().starts_with("card"))
        .flat_map(|c| entries(c.path()))
        .any(|o| {
            std::fs::read_to_string(o.path().join("status")).is_ok_and(|s| s.trim() == "connected")
        })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::super::{PREFIX, chain};
    use super::*;

    const PW: &str = r#"{"password": "right password"}"#;

    fn a_model(_: Option<u8>) -> Option<Model> {
        Some(Model {
            source: Source {
                url: "http://127.0.0.1:1/never".into(),
                size: Some(1),
                max: 1,
                sha256: "ab12".into(),
            },
            dir: "m".into(),
            file: "v.onnx".into(),
        })
    }

    /// Puts the files where the real install puts them, without a network.
    fn fake_install(
        card: &Card,
        m: &Model,
        p: &Places,
        keep_list: &dyn Fn(&str) -> Result<(), Fail>,
        say: &mut dyn FnMut(Step),
    ) -> Result<(), Fail> {
        say(Step::Driver(5, Some(10)));
        if card.pci_id == "10de:2584" {
            return Err(Fail::new("card.space", "Too little room."));
        }
        // The line broke between the driver and the model.
        let broken = card.pci_id == "10de:2582" && Kept::load(&p.dir).installed.is_none();
        fs::create_dir_all(p.driver().join("lib")).unwrap();
        fs::write(p.driver().join("icd.json"), "driver").unwrap();
        let sum = install::sha256_of(&p.driver().join("icd.json")).unwrap();
        keep_list(&format!("{sum}  icd.json\n"))?;
        let mut k = Kept::load(&p.dir);
        k.installed = Some(hw::NVIDIA_DRIVER.into());
        k.model = (!broken).then(|| m.source.sha256.clone());
        k.starts = 0;
        k.save(&p.dir).unwrap();
        if broken {
            return Err(Fail::new("card.download", "The download did not finish."));
        }
        Ok(())
    }

    fn works(_: &Card, _: u8) -> Check {
        Check {
            ok: true,
            ..Check::failed("", "")
        }
    }

    struct Box_ {
        l: Arc<Live>,
        dir: PathBuf,
        slot: PathBuf,
    }

    fn a_box(tag: &str, device: &str, check: fn(&Card, u8) -> Check) -> Box_ {
        let dir = std::env::temp_dir().join(format!("alpd-gpu-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let slot = dir.join("sys/bus/pci/devices/0000:01:00.0");
        fs::create_dir_all(&slot).unwrap();
        for (f, v) in [
            ("class", "0x030000"),
            ("vendor", "0x10de"),
            ("device", device),
        ] {
            fs::write(slot.join(f), v).unwrap();
        }
        let l = Live::new(chain::Store::new(dir.join("chain")));
        let l = Arc::new(Live {
            require_index: false,
            password_ok: |pw| match pw {
                "right password" => Ok(()),
                _ => Err(Fail::new("password.wrong", "That is not the password.")),
            },
            cards: Cards {
                sys: dir.join("sys"),
                places: Places {
                    dir: dir.join("gpu"),
                    firmware: dir.join("firmware"),
                },
                list: dir.join("index/files.sha256"),
                model: a_model,
                install: fake_install,
                check,
                parts: |_, _| Ok(()),
                tell: |_| {},
                status: dir.join("status"),
                ..Cards::new()
            },
            ..Arc::try_unwrap(l).ok().unwrap()
        });
        Box_ { l, dir, slot }
    }

    impl Box_ {
        fn post(&self, path: &str, b: &str) -> (u16, Value) {
            let r = self.l.handle(&Request {
                method: "POST".into(),
                path: format!("{PREFIX}{path}"),
                body: b.as_bytes().to_vec().into(),
                ..Request::default()
            });
            (r.status, serde_json::from_slice(&r.body).unwrap())
        }

        fn phase(&self) -> String {
            self.l.card_json()["phase"].as_str().unwrap().into()
        }

        fn installed(&self) {
            assert_eq!(self.post("gpu/install", PW).0, 202);
            // Up to a minute: a busy computer writes slowly.
            for _ in 0..6000 {
                if lock(&self.l.cards.step).is_none() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("the install never ended");
        }

        /// The next start, with NVIDIA's driver.
        fn restart(&self) {
            let _ = fs::remove_file(self.slot.join("driver"));
            std::os::unix::fs::symlink("../../drivers/nvidia", self.slot.join("driver")).unwrap();
        }

        /// Why smart search waits.
        fn gate(&self) -> Option<&'static str> {
            self.l.cards.look().2.wait_key()
        }
    }

    impl Drop for Box_ {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    /// The whole way: found, installed, restarted, checked, used.
    #[test]
    fn the_scan_waits_until_the_card_can_be_used() {
        static TIMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let b = a_box("way", "0x2507", |c, r| {
            TIMES.fetch_add(1, Ordering::SeqCst);
            works(c, r)
        });
        let v = b.l.card_json();
        assert_eq!(v["name"], "NVIDIA GeForce RTX 3050");
        assert_eq!((&v["phase"], &v["note"]), (&json!("offer"), &json!(true)));
        assert_eq!(b.gate(), Some("card3.wait.offer"));

        b.installed();
        assert_eq!(b.phase(), "restart");
        assert_eq!(b.l.card_json()["note"], false);
        assert_eq!(b.gate(), Some("card3.wait.restart"));
        // Nothing is checked before the restart.
        assert_eq!(b.l.card_step(), Phase::Restart);

        b.restart();
        assert_eq!(b.gate(), Some("card3.wait.check"));
        assert_eq!(b.l.card_step(), Phase::Ready);
        assert_eq!(b.gate(), None);

        // After the next start the files are compared again; the card is
        // not.
        b.l.cards.compared.store(false, Ordering::SeqCst);
        assert_eq!(b.phase(), "check");
        let checks = TIMES.load(Ordering::SeqCst);
        assert_eq!(b.l.card_step(), Phase::Ready);
        assert_eq!(TIMES.load(Ordering::SeqCst), checks);

        // The model server gave the card up while it worked.
        fs::write(
            b.dir.join("status"),
            Status::Processor("lost".into()).text(),
        )
        .unwrap();
        assert_eq!(b.phase(), "failed");
        assert_eq!(b.post("gpu/retry", "{}").0, 200);
        assert_eq!(b.l.card_step(), Phase::Ready);
    }

    /// The model server's unit gets the card exactly while it is ready, and
    /// smart search hears each change once.
    #[test]
    fn smart_search_is_told_about_every_change_once() {
        static HEARD: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let mut b = a_box("told", "0x2507", works);
        let c = &mut Arc::get_mut(&mut b.l).unwrap().cards;
        c.parts = |card, _| {
            lock(&HEARD).push(format!("card {}", card.is_some()));
            Ok(())
        };
        c.tell = |w| lock(&HEARD).push(w.unwrap_or("go").into());
        let heard = || std::mem::take(&mut *lock(&HEARD));
        b.l.card_sync();
        b.l.card_sync();
        assert_eq!(heard(), ["card false", "card3.wait.offer"]);
        b.installed();
        b.restart();
        b.l.card_step();
        assert_eq!(
            heard(),
            ["card false", "card3.wait.check", "card true", "go"]
        );
        assert_eq!(b.post("gpu/use", r#"{"processor": true}"#).0, 200);
        b.l.card_sync();
        assert_eq!(heard(), ["card false", "go"]);
    }

    #[test]
    fn a_driver_needs_the_password_to_come_and_to_go() {
        let b = a_box("password", "0x2507", works);
        for path in ["gpu/install", "gpu/remove"] {
            let (s, v) = b.post(path, r#"{"password": "guess"}"#);
            assert_eq!(
                v["error"]["key"].as_str().or(v["key"].as_str()),
                Some("password.wrong"),
                "{s} {v}"
            );
        }
        assert_eq!(b.phase(), "offer");
        b.installed();
        assert_eq!(b.post("gpu/remove", PW).0, 200);
        assert_eq!(b.phase(), "offer");
        // Whoever removed it is not asked again.
        assert_eq!(b.l.card_json()["note"], false);
        assert!(!b.dir.join("gpu/nvidia").exists());
        assert!(!b.l.cards.list.exists());
    }

    #[test]
    fn not_now_ends_the_note_and_the_processor_ends_the_wait() {
        let b = a_box("notnow", "0x2507", works);
        assert_eq!(b.post("gpu/not-now", "{}").0, 200);
        let v = b.l.card_json();
        assert_eq!((&v["phase"], &v["note"]), (&json!("offer"), &json!(false)));
        assert_eq!(b.gate(), Some("card3.wait.offer"));
        assert_eq!(b.post("gpu/use", r#"{"processor": 1}"#).0, 400);
        assert_eq!(b.post("gpu/use", r#"{"processor": true}"#).0, 200);
        assert_eq!(b.gate(), None);
        assert_eq!(b.phase(), "processor");
        assert_eq!(b.post("gpu/use", r#"{"processor": false}"#).0, 200);
        assert_eq!(b.phase(), "offer");
    }

    #[test]
    fn changed_driver_files_are_never_used() {
        let b = a_box("changed", "0x2507", |_, _| panic!("not with these files"));
        b.installed();
        b.restart();
        fs::write(b.dir.join("gpu/nvidia/icd.json"), "other").unwrap();
        assert_eq!(b.l.card_step(), Phase::Offer);
        assert_eq!(b.l.card_json()["error"]["key"], "card.files");

        // Changed after the card was checked, while the computer was off.
        let b = a_box("changed2", "0x2507", works);
        b.installed();
        b.restart();
        assert_eq!(b.l.card_step(), Phase::Ready);
        fs::write(b.dir.join("gpu/nvidia/icd.json"), "other").unwrap();
        b.l.cards.compared.store(false, Ordering::SeqCst);
        assert_eq!(b.l.card_step(), Phase::Offer);
    }

    #[test]
    fn a_slow_card_leaves_the_scan_to_the_processor_and_a_broken_one_waits() {
        let b = a_box("slow", "0x2507", |_, _| Check::failed("slower", ""));
        b.installed();
        b.restart();
        assert_eq!(b.l.card_step(), Phase::Slower);
        assert_eq!(b.gate(), None);

        let b = a_box("broken", "0x2507", |_, _| Check::failed("wrong", ""));
        b.installed();
        b.restart();
        assert_eq!(b.l.card_step(), Phase::Failed);
        assert_eq!(b.gate(), Some("card3.wait.failed"));
    }

    #[test]
    fn a_failed_install_says_why_and_can_be_tried_again() {
        let b = a_box("fails", "0x2584", works);
        b.installed();
        assert_eq!(b.phase(), "offer");
        assert_eq!(b.l.card_json()["error"]["key"], "card.space");
        b.installed();
    }

    /// The driver is there, the model is not: ALP-OS fetches the rest, and a
    /// restart in between already knows that the card shows the picture.
    #[test]
    fn a_download_that_broke_in_the_middle_goes_on() {
        let b = a_box("half", "0x2582", works);
        let out = b.slot.join("drm/card0/card0-HDMI-A-1");
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("status"), "connected\n").unwrap();
        b.installed();
        assert_eq!(b.phase(), "refit");
        assert_eq!(b.l.card_json()["error"]["key"], "card.download");
        assert_eq!(b.gate(), Some("card3.wait.refit"));
        assert!(Kept::load(&b.dir.join("gpu")).screen);
        b.installed();
        assert_eq!(b.phase(), "restart");
    }

    #[test]
    fn the_share_of_a_size_known_as_about_stays_under_100() {
        for d in [0, 1, 312_000_000, 330_000_000, 400 << 20] {
            let a = about(d).unwrap();
            assert!(d < a && d * 100 / a < 100, "{d} of {a}");
        }
    }

    #[test]
    fn no_card_or_no_search_on_this_computer_says_nothing() {
        let mut b = a_box("none", "0x2507", works);
        Arc::get_mut(&mut b.l).unwrap().cards.model = |_| None;
        assert!(b.l.card_json().is_null());
        assert_eq!(b.gate(), None);
        assert_eq!(b.post("gpu/install", PW).0, 400);

        // GTX 1060: named, and the processor scans as before.
        let b = a_box("old", "0x1c03", works);
        assert_eq!(b.phase(), "not_supported");
        assert_eq!(b.gate(), None);
        assert_eq!(b.post("gpu/install", PW).0, 400);
    }

    /// Every `gpu/` call needs the signed-in console.
    #[test]
    fn no_call_is_free() {
        for r in ["install", "remove", "not-now", "use", "retry", "picture-ok"] {
            let r = &format!("gpu/{r}");
            assert!(!crate::live_api::free_route(r), "{r}");
        }
    }
}
