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
//! **Smart search** asks [`Live::card_gate`] before it starts (it is the
//! `StartGate` of `alp_ml::switch`), calls [`Live::card_unit`] so the model
//! server starts with or without the card, and is called back through
//! [`Live::when_card_changes`] when the answer changed.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alp_hw::gpu::{self as hw, Card, Needs};
use alp_live::fail::Fail;
use alp_live::gpu::install::{self, Installed, Model, Places, Source, Step};
use alp_live::gpu::{self, Checked, FILE_LIST, Kept, Now, Phase, boot};
use alp_live::work::{self, Kind, Wait, Work};
use alp_live::{index, live};
use alp_ml::card::{CHECK_PATH, Check, STATUS_PATH, Status};
use alp_ml::models::{self, Spec};
use alp_ml::switch::{self, Gate, StartGate};
use serde_json::{Value, json};

use super::{Live, body, lock, password_field, systemctl, systemctl_ok};
use crate::console::{Request, Response};

/// Up for this long, a start went well.
const WENT_WELL: Duration = Duration::from_secs(120);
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

type Changed = Box<dyn Fn() + Send + Sync>;

/// The card part of [`Live`].
pub(super) struct Cards {
    sys: PathBuf,
    places: Places,
    list: PathBuf,
    /// The search model for this computer (replaced in unit tests).
    model: fn() -> Option<Model>,
    /// Installs (replaced in unit tests).
    #[allow(clippy::type_complexity)]
    install: fn(&Card, &Model, &Places, &mut dyn FnMut(Step)) -> Result<Installed, Fail>,
    /// Tries the card (replaced in unit tests).
    check: fn(&Card) -> Check,
    status: PathBuf,
    /// Changes of what is kept, one at a time.
    change: Mutex<()>,
    /// The install that runs, and what it does.
    step: Mutex<Option<Step>>,
    checking: AtomicBool,
    /// Why the last install failed.
    error: Mutex<Option<Fail>>,
    refit: Mutex<Option<Instant>>,
    /// The line "waits for the graphics card" on the live panel.
    waiting: Mutex<Option<Work>>,
    changed: Mutex<Option<Changed>>,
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

/// Computed once: neither the rating nor the memory changes while ALP-OS
/// runs.
fn this_computers_model() -> Option<Model> {
    static MODEL: std::sync::OnceLock<Option<Model>> = std::sync::OnceLock::new();
    MODEL
        .get_or_init(|| {
            let (r, _) = live::hardware().ok()?;
            let rating = alp_hw::rating::rate(&r).score;
            models::for_box(rating, r.ram_bytes).map(|s| install_model(&s))
        })
        .clone()
}

/// The lines the units need for this card, from the image to `/run`.
fn unit_parts(card: Option<&Card>) {
    let part = card.map(|c| match c.needs {
        Needs::NvidiaDriver => "nvidia.conf",
        _ => "amd.conf",
    });
    for d in UNIT_DIRS {
        let to = Path::new(d).join("50-card.conf");
        let _ = std::fs::remove_file(&to);
        if let Some(p) = part {
            let r = std::fs::create_dir_all(d)
                .and_then(|()| std::fs::copy(Path::new(UNIT_PARTS).join(p), &to));
            if let Err(e) = r {
                eprintln!("alpd: graphics card: {}: {e}", to.display());
            }
        }
    }
    systemctl(&["daemon-reload"]);
}

fn run_check(card: &Card) -> Check {
    unit_parts(Some(card));
    let _ = std::fs::remove_file(CHECK_PATH);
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
            install: install::install,
            check: run_check,
            status: STATUS_PATH.into(),
            change: Mutex::new(()),
            step: Mutex::new(None),
            checking: AtomicBool::new(false),
            error: Mutex::new(None),
            refit: Mutex::new(None),
            waiting: Mutex::new(None),
            changed: Mutex::new(None),
        }
    }

    /// The card, unless smart search cannot run on this computer at all:
    /// then a driver would be of no use.
    fn card(&self) -> Option<Card> {
        let cards = hw::cards(&self.sys);
        let card = hw::pick(&cards)?.clone();
        (self.model)().map(|_| card)
    }

    fn now(&self, card: &Card) -> Now {
        Now {
            installing: lock(&self.step).is_some(),
            checking: self.checking.load(Ordering::SeqCst),
            driver_on: card.driver.as_deref() == Some("nvidia"),
            model: (self.model)().map_or_else(String::new, |m| m.source.sha256),
            gave_up: std::fs::read_to_string(&self.status)
                .ok()
                .and_then(|t| Status::parse(&t))
                .is_some_and(|s| matches!(s, Status::Processor(_))),
        }
    }

    fn look(&self) -> (Option<Card>, Kept, Phase) {
        let card = self.card();
        let kept = Kept::load(&self.places.dir);
        let phase = card
            .as_ref()
            .map_or(Phase::NoCard, |c| gpu::phase(Some(c), &kept, &self.now(c)));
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
        k.save(&self.places.dir)
            .map_err(|e| Fail::new("card.failed", format!("This could not be saved: {e}.")))
    }

    fn json(&self) -> Value {
        let (card, kept, phase) = self.look();
        let Some(card) = card else {
            return Value::Null;
        };
        let step = *lock(&self.step);
        let (name, done, all) = match step {
            None => (None, None, None),
            Some(Step::Driver(d, a)) => (Some("driver"), Some(d), a),
            Some(Step::Unpack) => (Some("unpack"), None, None),
            Some(Step::Model(d, a)) => (Some("model"), Some(d), a),
            Some(Step::Finish) => (Some("finish"), None, None),
        };
        let picture = boot::shows_the_picture();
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
            "error": lock(&self.error).as_ref().map(|e| json!({"key": e.key, "message": e.message})),
        })
    }
}

/// Asked by smart search before it starts.
pub struct CardGate(Phase);

impl StartGate for CardGate {
    fn check(&self) -> Gate {
        match self.0.wait_key() {
            Some(key) => Gate::Wait { key: key.into() },
            None => Gate::Go,
        }
    }
}

impl Live {
    pub(super) fn card_json(&self) -> Value {
        self.cards.json()
    }

    /// May smart search start now?
    pub fn card_gate(&self) -> CardGate {
        CardGate(self.cards.look().2)
    }

    /// Before the model server starts: its unit uses the card, or not.
    pub fn card_unit(&self) {
        let (card, _, phase) = self.cards.look();
        unit_parts(card.as_ref().filter(|_| phase == Phase::Ready));
    }

    /// `f` runs whenever the gate or what looks at the photos changed:
    /// smart search then plans its start again (`switch::plan_on`).
    pub fn when_card_changes(&self, f: impl Fn() + Send + Sync + 'static) {
        *lock(&self.cards.changed) = Some(Box::new(f));
    }

    /// Somebody signed in at this computer's screen: they see its picture.
    pub(super) fn card_seen(&self) {
        let picture = boot::shows_the_picture();
        if let Err(e) = self.cards.keep(|k| {
            gpu::went_well(k, picture, true);
        }) {
            // An install that runs clears the count itself.
            eprintln!("alpd: graphics card: sign-in not noted: {}", e.message);
        }
    }

    /// Follows the card in the background: the start went well, a driver
    /// for a new system version, the check, and the lines on the panel.
    pub fn watch_card(self: &Arc<Self>) {
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let up = Instant::now();
            let mut last = None;
            let mut well = false;
            loop {
                if !well && up.elapsed() >= WENT_WELL {
                    let picture = boot::shows_the_picture();
                    // Busy or not writable: again at the next look.
                    well = me
                        .cards
                        .keep(|k| {
                            gpu::went_well(k, picture, false);
                        })
                        .is_ok();
                }
                let phase = me.card_step();
                if last.is_some_and(|l| l != phase)
                    && let Some(f) = lock(&me.cards.changed).as_ref()
                {
                    f();
                }
                last = Some(phase);
                std::thread::sleep(LOOK);
            }
        });
    }

    /// One look of the watch. Returns the phase it leaves.
    fn card_step(self: &Arc<Self>) -> Phase {
        let (card, _, phase) = self.cards.look();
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
        self.cards.look().2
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
        if c.checking.swap(true, Ordering::SeqCst) {
            return;
        }
        let model = c.now(card).model;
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
            Ok(()) => {
                let got = (c.check)(card);
                eprintln!(
                    "alpd: graphics card check: {}",
                    serde_json::to_string(&got).unwrap_or_default()
                );
                c.keep(|k| {
                    k.check = Some(Checked {
                        with: gpu::check_key(card, &model),
                        ok: got.ok,
                        reason: got.reason.clone(),
                    });
                })
            }
        };
        if let Err(e) = r {
            eprintln!("alpd: graphics card: {}", e.message);
        }
        c.checking.store(false, Ordering::SeqCst);
    }

    /// Starts the install in the background.
    fn card_install(self: &Arc<Self>, card: Card) -> Result<(), Fail> {
        let c = &self.cards;
        let model = (c.model)().ok_or_else(no_use)?;
        {
            let mut s = lock(&c.step);
            if s.is_some() {
                return Err(Fail::new(
                    "driver.busy",
                    "A driver is already being installed.",
                ));
            }
            *s = Some(Step::Driver(0, None));
        }
        *lock(&c.error) = None;
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let c = &me.cards;
            let line = work::begin(Kind::GraphicsDriver);
            let mut say = |s: Step| {
                *lock(&c.step) = Some(s);
                match s {
                    Step::Driver(d, Some(a)) | Step::Model(d, Some(a)) => line.bytes(d, a),
                    _ => {}
                }
            };
            // Nothing else changes what is kept meanwhile.
            let one = lock(&c.change);
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                (c.install)(&card, &model, &c.places, &mut say)
            }))
            .unwrap_or_else(|_| {
                Err(Fail::new(
                    "card.failed",
                    "The driver could not be installed.",
                ))
            })
            .and_then(|i| match i.list {
                Some(l) => write_list(&c.list, &l),
                None => Ok(()),
            });
            drop(one);
            match r {
                Ok(()) => {
                    let screen = hung_screen(&c.sys, &card.slot);
                    let _ = c.keep(|k| {
                        k.processor = false;
                        k.not_now = None;
                        k.screen |= screen;
                    });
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
                let _one = lock(&c.change);
                install::remove(&c.places)?;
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
                self.card_seen();
            }
            _ => return Err(Fail::new("request.path", "No such call.")),
        }
        Ok(Response::json(200, &json!({})))
    }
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
    std::fs::rename(&part, to).map_err(bad)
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
