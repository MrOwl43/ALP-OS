// SPDX-License-Identifier: AGPL-3.0-or-later
//! The check of all files for damage (spec block 4, ADR 0028: built for tens
//! of terabytes): when it runs, where its place is kept and what it found.
//! What `btrfs` says is read in [`alp_storage::scrub`].
//!
//! Owner's rule (ADR 0082): it never begins by itself, not every month, not
//! while nobody uses the computer and not after a power cut. The person
//! starts it in Settings and can stop it there. It makes way for our own work
//! on the disks and goes on after it. After a restart it stands still until
//! the person presses again, and then goes on from the same place. `btrfs`
//! keeps that place in [`BTRFS_NOTES`], which a restart empties, so it is
//! copied to the state partition and put back before the check goes on.
//!
//! An unclean stop (a power cut, a crash, an empty battery) is only noted
//! ([`opening`]): what was being written then may be on one disk of a mirror
//! only, so the next check the person asks for reads from the beginning.
//!
//! Two jobs that are no check but a copy use the same program, and go on by
//! themselves: what a mirror's disk missed while it was away is copied to it
//! ([`crate::repair`]), and a copy to a second disk that missed something is
//! completed ([`crate::diskadd`]).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use alp_storage::grow;
use alp_storage::pool::System;
use alp_storage::scrub::{self, Facts, Phase, Step};
use serde_json::{Value, json};

use crate::events::{self, Event};
use crate::fail::Fail;
use crate::pool::{self, TOP_MNT};

/// Where `btrfs` keeps the place of a check.
const BTRFS_NOTES: &str = "/var/lib/btrfs";
/// Our copy of it, and our own notes ([`Notes`]).
const PLACE: &str = "/var/lib/alp/pool-check.place";
const NOTES: &str = "/var/lib/alp/pool-check";
/// There while a mirror is open for writing. Still there at the next open:
/// it was not closed.
const OPEN: &str = "pool-open";
/// Both disks have to be compared: `new` until a check from the beginning was
/// made ready, then `begun` until its end. An unclean stop meanwhile makes it
/// `new` again: files were written behind the check. One file, so any number
/// of unclean stops is one compare.
const UNCLEAN: &str = "pool-unclean";
/// Where that is noted when the system disk takes nothing.
const RAM: &str = "/run/alp";
/// Where both are.
const MARKS: &str = "/var/lib/alp";
/// One unit per way to run it: `start` or `resume`.
const UNITS: &str = "alp-pool-check@*.service";
/// What the unit reads: `ON=` the pool, or one disk of it. While a lost disk
/// is still part of the pool a check of all its disks never ends well: btrfs
/// calls it aborted.
const ON: &str = "/run/alp/pool-check.on";
/// Damage without a good copy.
pub const CODE: &str = "ALP-STO-127";

/// How often [`tick`] is called.
pub const EVERY: Duration = Duration::from_secs(60);
/// How often the percent on the screen is read again while a check runs.
const FIGURE: Duration = Duration::from_secs(5);
/// Idle this many looks in a row before a check begins or goes on.
const IDLE_LOOKS: u32 = 10;
/// Busy this many looks in a row before it stops: one short burst does not.
const BUSY_LOOKS: u32 = 2;
/// After the person stopped a check it stays stopped for so long.
const HELD: Duration = Duration::from_secs(24 * 3600);
/// A start that did not work is not repeated at once.
const START_AGAIN: Duration = Duration::from_secs(3600);
/// More than this over the network is somebody uploading or watching.
const NET_BUSY: u64 = 200 * 1024;
/// Programs use more than this share of the processor, in percent. Only
/// programs: the check itself and the disks' encryption run in the kernel,
/// and must not stop the check.
const CPU_BUSY: u64 = 30;

/// What is kept over a restart, one `name=value` per line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Notes {
    /// The file system these are about: another pool starts afresh.
    pool: String,
    /// A check was started and its end is not noted yet.
    open: bool,
    /// The last finished check: when, and what it found.
    last: Option<u64>,
    repaired: u64,
    lost: u64,
    /// Writes that did not arrive ([`crate::repair::writes`]) when the open
    /// check began.
    writes: u64,
}

impl Notes {
    fn read(text: &str, pool: &str) -> Self {
        let mut n = Self::default();
        for (name, value) in text.lines().filter_map(|l| l.split_once('=')) {
            match name {
                "pool" => n.pool = value.into(),
                "open" => n.open = value == "1",
                "last" => n.last = value.parse().ok(),
                "repaired" => n.repaired = value.parse().unwrap_or(0),
                "lost" => n.lost = value.parse().unwrap_or(0),
                "writes" => n.writes = value.parse().unwrap_or(0),
                _ => {}
            }
        }
        if n.pool == pool {
            n
        } else {
            Self {
                pool: pool.into(),
                ..Self::default()
            }
        }
    }

    fn text(&self) -> String {
        let last = self
            .last
            .map_or_else(String::new, |t| format!("last={t}\n"));
        format!(
            "pool={}\nopen={}\n{last}repaired={}\nlost={}\nwrites={}\n",
            self.pool,
            u8::from(self.open),
            self.repaired,
            self.lost,
            self.writes
        )
    }
}

/// Processor time in ticks and network bytes since the start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Load {
    programs: u64,
    all: u64,
    net: u64,
}

impl Load {
    /// From `/proc/stat` and `/proc/net/dev`.
    pub(crate) fn read(stat: &str, net: &str) -> Option<Self> {
        let cpu: Vec<u64> = stat
            .lines()
            .find_map(|l| l.strip_prefix("cpu "))?
            .split_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect();
        // user nice system idle iowait irq softirq steal; the rest is
        // counted in the first two already.
        if cpu.len() < 4 {
            return None;
        }
        let net = net
            .lines()
            .filter_map(|l| l.split_once(':'))
            .filter(|(name, _)| name.trim() != "lo")
            .map(|(_, v)| {
                let v: Vec<u64> = v
                    .split_whitespace()
                    .map(|x| x.parse().unwrap_or(0))
                    .collect();
                v.first().unwrap_or(&0) + v.get(8).unwrap_or(&0)
            })
            .sum();
        Some(Self {
            programs: cpu[0] + cpu[1],
            all: cpu.iter().take(8).sum(),
            net,
        })
    }

    /// Did programs or people keep the computer busy since `before`?
    /// Counters that went back (a network card unplugged) count as quiet.
    pub(crate) fn busy_since(&self, before: &Self, secs: u64) -> bool {
        let all = self.all.saturating_sub(before.all).max(1);
        let programs = self.programs.saturating_sub(before.programs);
        programs * 100 / all >= CPU_BUSY
            || self.net.saturating_sub(before.net) / secs.max(1) >= NET_BUSY
    }
}

#[derive(Debug, Default)]
struct Watch {
    before: Option<(Load, Instant)>,
    idle: u32,
    busy: u32,
    started: Option<Instant>,
    /// For the state: percent while a check is open.
    percent: Option<u8>,
    running: bool,
    notes: Notes,
    /// The person stopped it: a copy that is owed waits for [`HELD`].
    held: Option<Instant>,
    /// It runs once more, because the end of the last run was doubtful.
    again: bool,
    /// Asked for, or a copy that is owed.
    goes_on: bool,
}

/// What the state says of it, without waiting for `btrfs`.
#[derive(Debug, Clone, Default)]
struct Shown {
    running: bool,
    percent: Option<u8>,
    notes: Notes,
    held: bool,
    /// Stopped now, and goes on without a press.
    goes_on: bool,
}

impl Shown {
    /// How far it is now. Whether it ended or was stopped is for [`tick`].
    fn follow(&mut self, now: &scrub::Status) {
        if self.running && now.phase == Phase::Running {
            self.percent = Some(now.percent());
        }
    }
}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);
/// Wakes [`wait`]: the person pressed something.
static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());
/// The person stopped the check; [`tick`] takes note of it.
static STOPPED: AtomicBool = AtomicBool::new(false);
static WATCH: Mutex<Option<Watch>> = Mutex::new(None);
/// The person asked for a check ("Check my files"): it does not wait for an
/// idle computer. A restart forgets it, and the check then stands still.
static ASKED: AtomicBool = AtomicBool::new(false);

fn open<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Until the next look: [`EVERY`], or at once when the person pressed
/// something. Only the watch waits here and looks; a request never does.
/// Meanwhile the percent of a check that runs is kept fresh: the whole look
/// is too rare for it, and a check of an hour showed 0% for its first minute.
pub fn wait() {
    let end = Instant::now() + EVERY;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if woken_within(left.min(FIGURE)) || left <= FIGURE {
            return;
        }
        // Its own statement: the lock must be free again before the next one.
        let runs = open(&SHOWN).as_ref().is_some_and(|s| s.running);
        if runs
            && let Some(status) = scrub::status(TOP_MNT, &mut System)
            && let Some(s) = open(&SHOWN).as_mut()
        {
            s.follow(&status);
        }
    }
}

fn woken_within(time: Duration) -> bool {
    let (mut woken, _) = WAKE
        .1
        .wait_timeout_while(open(&WAKE.0), time, |woken| !*woken)
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    std::mem::take(&mut *woken)
}

fn wake() {
    *open(&WAKE.0) = true;
    WAKE.1.notify_all();
}

/// Ask for a check now. The watch begins it at once.
pub fn ask() -> Result<(), Fail> {
    if pool::record().is_none() || !crate::archive::is_open() {
        return Err(Fail::new(
            "archive.not_open",
            "Your archive is not ready. Check that all its disks are plugged in.",
        ));
    }
    if pool::is_degraded() {
        return Err(Fail::new(
            "check.degraded",
            "One of your photo disks is missing. Its copy has to be put right first; then the files can be checked.",
        ));
    }
    // It would wait for days without a word (ADR 0058).
    if pool::record().is_some_and(|r| waits_for_copy(&r)) {
        return Err(Fail::new(
            "check.copying",
            "Your archive is being copied to or from a second hard disk. The files can be checked when that is done.",
        ));
    }
    // `look` would drop it without a word (ADR 0067).
    if crate::repair::noted() {
        return Err(Fail::new(
            "check.repairing",
            "The second copy of your photos has to be put right first. That happens after a restart; then the files can be checked.",
        ));
    }
    STOPPED.store(false, Ordering::Relaxed);
    ASKED.store(true, Ordering::Relaxed);
    wake();
    Ok(())
}

/// A second disk joins or leaves: no check until that is done, also not one
/// that was asked for. A check that must follow a copy is another matter.
fn waits_for_copy(rec: &pool::Record) -> bool {
    rec.adding
        .as_ref()
        .is_some_and(|a| a.step != pool::AddStep::Check)
}

/// `repairing`: the first disk missed something, and the copy waits for its
/// repair, which is this check.
fn stands_back(rec: &pool::Record, repairing: bool) -> bool {
    waits_for_copy(rec) && !repairing
}

/// Before a second disk joins: a check that runs keeps its place, for the
/// next press.
pub(crate) fn give_way() {
    ASKED.store(false, Ordering::Relaxed);
    stop();
}

/// The person has enough of it. A press goes on from the same place.
pub fn ask_stop() {
    ASKED.store(false, Ordering::Relaxed);
    STOPPED.store(true, Ordering::Relaxed);
    show_stopped(stop());
    wake();
}

/// `ended`: one that did not end is not shown as stopped.
fn show_stopped(ended: bool) {
    if let Some(s) = open(&SHOWN).as_mut() {
        s.running &= !ended;
        s.held = true;
    }
}

fn watch() -> std::sync::MutexGuard<'static, Option<Watch>> {
    WATCH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn btrfs_note(uuid: &str) -> PathBuf {
    Path::new(BTRFS_NOTES).join(format!("scrub.status.{uuid}"))
}

/// Written beside and renamed, so a power cut leaves the old or the new.
fn write_whole(at: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut new = at.as_os_str().to_owned();
    new.push(".new");
    let new = PathBuf::from(new);
    let mut f = fs::File::create(&new)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    fs::rename(&new, at)?;
    match at.parent() {
        Some(dir) => fs::File::open(dir)?.sync_all(),
        None => Ok(()),
    }
}

/// Copies the place of a check when it changed.
fn copy_place(from: &Path, to: &Path) {
    let Ok(now) = fs::read(from) else {
        return;
    };
    if fs::read(to).is_ok_and(|old| old == now) {
        return;
    }
    if let Some(dir) = to.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Err(e) = write_whole(to, &now) {
        eprintln!("alpd: damage check: its place was not kept: {}", e.kind());
    }
}

pub(crate) fn systemctl(args: &[&str]) -> bool {
    Command::new("systemctl")
        .args(args)
        .status()
        .is_ok_and(|s| s.success())
}

/// Called by alpd's watch after every [`wait`]. `working`: something of ours uses the
/// disks (a job, a restore, an encryption, switching off).
pub fn tick(working: bool) {
    look(working);
    let shown = watch().as_ref().map(|w| Shown {
        running: w.running,
        percent: w.percent,
        notes: w.notes.clone(),
        held: w.held.is_some_and(|t| t.elapsed() < HELD),
        goes_on: w.goes_on,
    });
    *open(&SHOWN) = shown;
}

fn look(working: bool) {
    let Some(rec) = pool::record() else {
        // One that was asked for was meant for the archive that is gone.
        ASKED.store(false, Ordering::Relaxed);
        *watch() = None;
        return;
    };
    // Not on a pool that lost a disk: every disk that is left is needed for
    // the rebuild first, and a read-only pool cannot repair anything.
    if !crate::archive::is_open() || pool::is_degraded() {
        if let Some(w) = watch().as_mut() {
            w.running = false;
        }
        return;
    }
    // While files are copied to or from a second disk (ADR 0058) the check
    // waits. A copy that missed something is checked right after it; when
    // the person stops that check, a day later, as any other. What the first
    // disk missed meanwhile is repaired now: the copy waits for that.
    let repairing = crate::repair::noted();
    if stands_back(&rec, repairing) {
        ASKED.store(false, Ordering::Relaxed);
        if let Some(w) = watch().as_mut() {
            w.running = false;
        }
        return;
    }
    // A disk of the mirror missed something. That is put right first, and
    // only after the next start with every disk (ADR 0067).
    if repairing && !crate::repair::turn() {
        ASKED.store(false, Ordering::Relaxed);
        if watch()
            .as_mut()
            .is_some_and(|w| std::mem::take(&mut w.running))
        {
            stop();
        }
        return;
    }
    let recheck = rec.adding.is_some() && !waits_for_copy(&rec);
    let here = btrfs_note(&rec.fs_uuid);
    let mut guard = watch();
    let w = guard.get_or_insert_with(|| Watch {
        notes: Notes::read(&fs::read_to_string(NOTES).unwrap_or_default(), &rec.fs_uuid),
        ..Watch::default()
    });
    if w.notes.pool != rec.fs_uuid {
        *w = Watch {
            notes: Notes::read("", &rec.fs_uuid),
            ..Watch::default()
        };
    }
    // A repair noted before 0.3 owes one without saying so.
    let unclean = owed().or_else(|| repairing.then(|| "new".into()));
    let first = w.before.is_none();
    let copy = repairing || recheck;
    if unclean.as_deref() == Some("new") {
        w.goes_on = copy || ASKED.load(Ordering::Relaxed);
        if !w.goes_on {
            // Nothing half done is worth going on with: files were written
            // behind it. The next check starts afresh.
            (w.running, w.percent) = (false, None);
            w.notes.open = false;
            return;
        }
        // One that still runs reads on behind what has to be read again.
        stop();
        if let Err(e) = from_the_start(&mut w.notes, &here, Path::new(PLACE), Path::new(MARKS)) {
            eprintln!("alpd: damage check: not started over: {e}");
            return;
        }
        forget(&Path::new(RAM).join(UNCLEAN));
        eprintln!("alpd: damage check: both disks are compared from the beginning");
    }
    // After a restart: put the place back before anything is asked.
    if w.notes.open && !here.exists() {
        copy_place(Path::new(PLACE), &here);
    }
    let Some(status) = scrub::status(TOP_MNT, &mut System) else {
        return;
    };
    let doubtful = status.doubtful;
    let status = status.or_again(w.again || !w.notes.open);

    let read = |p: &str| fs::read_to_string(p).unwrap_or_default();
    let now = Load::read(&read("/proc/stat"), &read("/proc/net/dev"));
    if STOPPED.swap(false, Ordering::Relaxed) {
        w.held = Some(Instant::now());
        w.idle = 0;
    }
    // Woken early: too short a time to say how busy the computer is, and
    // no look of its own to count.
    let early = w.before.is_some_and(|(_, at)| at.elapsed() < EVERY / 2);
    let busy = working
        || match (now, w.before) {
            (Some(n), Some((b, at))) => n.busy_since(&b, at.elapsed().as_secs()),
            // The first look has nothing to compare with.
            _ => true,
        };
    if !early {
        w.before = now.map(|n| (n, Instant::now()));
        (w.idle, w.busy) = if busy {
            (0, w.busy.saturating_add(1))
        } else {
            (w.idle.saturating_add(1), 0)
        };
    }
    let held = w.held.is_some_and(|t| t.elapsed() < HELD);

    // It ran on while alpd was started again: somebody asked for it.
    if first && !copy && status.phase == Phase::Running {
        ASKED.store(true, Ordering::Relaxed);
    }
    let asked = ASKED.load(Ordering::Relaxed);
    w.goes_on = asked || (copy && !held);
    let step = scrub::next(facts(
        Facts {
            status,
            open: w.notes.open,
            wanted: asked || copy,
            idle: !held
                && w.idle >= IDLE_LOOKS
                && w.started.is_none_or(|t| t.elapsed() >= START_AGAIN),
            busy: working || w.busy >= BUSY_LOOKS,
        },
        at_once(asked, repairing, held),
        working,
        w.started.map(|t| t.elapsed()),
    ));
    w.running = status.phase == Phase::Running;
    w.percent = w.notes.open.then(|| status.percent());
    match step {
        Step::Wait => {
            if w.running {
                // It works, so the next stop may go on without the wait.
                w.started = None;
            }
        }
        Step::Start => {
            // The old result must not be read as the new one's: while it
            // cannot be taken away, nothing starts (K045-02).
            for old in [here.as_path(), Path::new(PLACE)] {
                if let Err(e) = fs::remove_file(old)
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    eprintln!("alpd: damage check: not started: {}: {e}", old.display());
                    w.started = Some(Instant::now());
                    return;
                }
            }
            w.notes.open = true;
            w.notes.writes = crate::repair::writes().unwrap_or(0);
            if !keep(&w.notes) {
                w.notes.open = false;
                return;
            }
            w.again = doubtful;
            if !begin(w, "start") {
                // Nothing runs, so nothing is half done.
                w.notes.open = false;
                w.percent = None;
                keep(&w.notes);
                return;
            }
            // Shown at once, not only after the next look.
            (w.running, w.percent) = (true, Some(0));
        }
        Step::Resume => {
            w.running = begin(w, "resume");
        }
        Step::Stop => {
            eprintln!(
                "alpd: damage check: stopped at {}%, other work first",
                status.percent()
            );
            w.running = !stop();
        }
        Step::Note => {
            let done = Notes {
                open: false,
                last: Some(events::now()),
                repaired: status.repaired,
                lost: status.lost,
                ..w.notes.clone()
            };
            // Written down before anything else says that it is done; the
            // next look tries again (K045-03).
            if !keep(&done) {
                return;
            }
            ASKED.store(false, Ordering::Relaxed);
            w.notes = done;
            let whole = !repairing || crate::repair::finish(status.lost, w.notes.writes);
            if whole {
                settle_counters(&rec);
            }
            w.percent = None;
            if whole {
                // It worked, however short: the next one need not wait.
                w.started = None;
                compared();
                if recheck {
                    crate::diskadd::checked();
                }
            }
            let _ = fs::remove_file(PLACE);
            eprintln!(
                "alpd: damage check: finished, {} repaired, {} without a good copy",
                status.repaired, status.lost
            );
            events::record(Event {
                at: events::now(),
                kind: "pool.check",
                disk: String::new(),
                size_bytes: status.total_bytes,
                mode: None,
                fs: Some("btrfs"),
                result: if status.lost == 0 { "done" } else { "failed" },
                code: (status.lost > 0).then(|| CODE.into()),
            });
        }
    }
    if w.notes.open {
        copy_place(&here, Path::new(PLACE));
    }
}

/// A repair begins without a quiet moment, as a check that was asked for,
/// but not after the person stopped it: only a press goes on then.
fn at_once(asked: bool, repairing: bool, held: bool) -> bool {
    asked || (repairing && !held)
}

/// What counts when the person asked for the check: only our own work on the
/// disks comes first, not a phone that uploads or a film being watched.
fn facts(f: Facts, asked: bool, working: bool, since_start: Option<Duration>) -> Facts {
    if !asked {
        return f;
    }
    Facts {
        // One that does not begin is tried again, but not all the time.
        idle: !working && since_start.is_none_or(|t| t >= 2 * EVERY),
        busy: working,
        ..f
    }
}

/// After a check of a mirror: what it put right counts as errors, which
/// would be taken for a disk that dropped out ([`crate::repair::look`]).
/// Writes that did not arrive meanwhile are noted first.
fn settle_counters(rec: &pool::Record) {
    if rec.can_lose() == 0 {
        return;
    }
    crate::repair::look();
    if !crate::repair::noted()
        && let Err(e) = grow::clear_errors(TOP_MNT, &mut System)
    {
        eprintln!("alpd: damage check: the counters were not cleared: {e}");
    }
}

/// Is a check of the pool `uuid` begun and its end not noted yet, or owed
/// after an unclean stop?
pub(crate) fn unfinished(uuid: &str) -> bool {
    owed().is_some() || Notes::read(&fs::read_to_string(NOTES).unwrap_or_default(), uuid).open
}

fn note(dir: &Path, name: &str, word: &str) -> Result<(), String> {
    pool::write_atomic(&dir.join(name), format!("{word}\n").as_bytes(), 0o644)
}

/// The next check begins at the beginning, whatever was half done: forget the
/// places first, then say so.
fn from_the_start(
    notes: &mut Notes,
    here: &Path,
    place: &Path,
    marks: &Path,
) -> Result<(), String> {
    let gone = |at: &Path| match fs::remove_file(at) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", at.display())),
        _ => Ok(()),
    };
    gone(place)?;
    gone(here)?;
    notes.open = false;
    keep_at(&marks.join("pool-check"), notes)?;
    note(marks, UNCLEAN, "begun")
}

/// Both disks have to be read from the beginning.
pub(crate) fn owe() {
    owe_at(Path::new(MARKS), Path::new(RAM));
}

/// The system disk may be full or broken: then in memory, until it can be
/// written down ([`closed_at`]).
fn owe_at(dir: &Path, ram: &Path) {
    let Err(e) = note(dir, UNCLEAN, "new") else {
        return;
    };
    eprintln!("alp-live: a compare of both disks could not be noted: {e}");
    if let Err(e) = note(ram, UNCLEAN, "new") {
        eprintln!("alp-live: not in memory either: {e}");
    }
}

/// What [`UNCLEAN`] says.
fn owed() -> Option<String> {
    owed_at(Path::new(MARKS), Path::new(RAM))
}

fn owed_at(dir: &Path, ram: &Path) -> Option<String> {
    // The one in memory is the later one.
    let read = |d: &Path| fs::read_to_string(d.join(UNCLEAN)).ok();
    let t = read(ram).or_else(|| read(dir))?;
    Some(t.trim().to_string())
}

/// Can an unclean stop leave the disks different? Also while the second copy
/// is still being made: it is then read again once it is there.
fn two_copies(rec: &pool::Record) -> bool {
    rec.lost == 0 && (rec.can_lose() > 0 || rec.only_first())
}

/// Before the pool is mounted: was it closed the last time? Durable before
/// anything is written to it. Never a reason not to open the archive.
pub(crate) fn opening(rec: &pool::Record) {
    // Open already: a close that did not work, not an unclean stop.
    if !two_copies(rec) || pool::top_is_there() {
        return;
    }
    opening_at(Path::new(MARKS), Path::new(RAM));
}

fn opening_at(dir: &Path, ram: &Path) {
    if dir.join(OPEN).exists() {
        owe_at(dir, ram);
    } else {
        in_use_at(dir);
    }
}

/// The mirror is written to from here on.
pub(crate) fn in_use() {
    in_use_at(Path::new(MARKS));
}

fn in_use_at(dir: &Path) {
    if let Err(e) = note(dir, OPEN, "open") {
        eprintln!("alp-live: an unclean stop now would not be noticed: {e}");
    }
}

/// Closed as it should be, or never written to.
pub(crate) fn closed() {
    closed_at(Path::new(MARKS), Path::new(RAM));
}

/// What is only in memory is written down first. While that does not work,
/// the next opening counts as one after an unclean stop, as it should.
fn closed_at(dir: &Path, ram: &Path) {
    let ram = ram.join(UNCLEAN);
    if ram.exists() {
        if let Err(e) = note(dir, UNCLEAN, "new") {
            eprintln!("alp-live: a compare of both disks could not be noted: {e}");
            return;
        }
        forget(&ram);
    }
    forget(&dir.join(OPEN));
}

/// Both disks were read whole since the last unclean stop.
pub(crate) fn compared() {
    for dir in [MARKS, RAM] {
        forget(&Path::new(dir).join(UNCLEAN));
    }
}

/// The marks are about a pool that is no more.
pub(crate) fn forget_marks() {
    compared();
    closed();
}

fn forget(at: &Path) {
    match fs::remove_file(at) {
        Ok(()) => {
            let _ = pool::sync_parent(at);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => eprintln!("alp-live: {}: {e}", at.display()),
    }
}

/// `false`: it did not start.
fn begin(w: &mut Watch, how: &str) -> bool {
    w.started = Some(Instant::now());
    let on = crate::repair::only().unwrap_or_else(|| TOP_MNT.into());
    let on = format!("ON={on}\n");
    if let Err(e) = pool::write_atomic(Path::new(ON), on.as_bytes(), 0o644) {
        eprintln!("alpd: damage check: not started: {e}");
        return false;
    }
    let unit = format!("alp-pool-check@{how}.service");
    let ok = systemctl(&["start", "--no-block", &unit]);
    eprintln!(
        "alpd: damage check: {how}{}",
        if ok { "" } else { " did not work" }
    );
    ok
}

fn keep(notes: &Notes) -> bool {
    let kept = keep_at(Path::new(NOTES), notes);
    if let Err(e) = &kept {
        eprintln!("alpd: damage check: {e}");
    }
    kept.is_ok()
}

fn keep_at(at: &Path, notes: &Notes) -> Result<(), String> {
    write_whole(at, notes.text().as_bytes()).map_err(|e| format!("notes not kept: {}", e.kind()))
}

/// End a running check and keep its place: before the pool closes (it
/// cannot be unmounted under a check) and when other work begins. Waits
/// until it has ended; nothing to do when none runs. `false`: it may still
/// run.
pub fn stop() -> bool {
    let ended = systemctl(&["stop", UNITS]);
    if !ended {
        eprintln!("ALP-OS: the damage check could not be stopped");
    }
    if let Some(rec) = pool::record()
        && Notes::read(&fs::read_to_string(NOTES).unwrap_or_default(), &rec.fs_uuid).open
    {
        copy_place(&btrfs_note(&rec.fs_uuid), Path::new(PLACE));
    }
    ended
}

/// Forget a check that is half done: files were written since then that it
/// would not read again (a copy to a second disk that missed something).
/// Also when nothing was looked at since alpd started: the notes on the disk
/// count then.
pub(crate) fn start_over(pool: &str) -> Result<(), String> {
    let mut guard = watch();
    let on_disk = || Notes::read(&fs::read_to_string(NOTES).unwrap_or_default(), pool);
    let notes = Notes {
        open: false,
        ..guard.as_ref().map_or_else(on_disk, |w| w.notes.clone())
    };
    if !keep(&notes) {
        return Err("the damage check's notes were not written".into());
    }
    if let Some(w) = guard.as_mut() {
        w.notes = notes;
    }
    let _ = fs::remove_file(PLACE);
    Ok(())
}

/// The person stopped the check: it does not go on by itself for a day.
pub(crate) fn is_held() -> bool {
    open(&SHOWN).as_ref().is_some_and(|s| s.held)
}

/// For the state: `null` without a pool. Never a file name.
pub fn json() -> Value {
    match open(&SHOWN).as_ref() {
        None => Value::Null,
        Some(w) => json!({
            "state": if w.running { "running" } else if w.notes.open { "paused" } else { "none" },
            "asked": ASKED.load(Ordering::Relaxed),
            // The person stopped it.
            "held": w.held,
            // Paused for other work; otherwise only a press goes on with it.
            "goes_on": w.goes_on,
            "percent": w.percent,
            "last": w.notes.last,
            "repaired": w.notes.repaired,
            "lost": w.notes.lost,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The check after a copy that missed something begins without waiting
    /// for a press, from the beginning; stopped by the person, it waits a day
    /// and is not forgotten.
    #[test]
    fn a_check_owed_after_a_copy_begins_but_a_stop_holds_it() {
        let owed = |idle: bool| Facts {
            status: scrub::Status {
                phase: Phase::Stopped,
                repaired: 0,
                lost: 0,
                done_bytes: 1,
                total_bytes: 2,
                doubtful: false,
            },
            open: false,
            wanted: true,
            idle,
            busy: false,
        };
        assert_eq!(
            scrub::next(facts(owed(true), false, false, None)),
            Step::Start
        );
        // Held: `idle` is never true for a day.
        assert_eq!(
            scrub::next(facts(owed(false), false, false, None)),
            Step::Wait
        );
        // So is a repair that was stopped: it does not begin by itself.
        assert!(at_once(false, true, false) && !at_once(false, true, true));
        assert!(at_once(true, true, true) && !at_once(false, false, false));
        // "Check now" does not wait.
        assert_eq!(
            scrub::next(facts(owed(false), true, false, None)),
            Step::Start
        );
    }

    /// Owner, 0.3.65: 0% until the check was stopped.
    #[test]
    fn the_percent_moves_while_it_runs() {
        let running = scrub::parse(
            "Status:           running\nTotal to scrub:   2103902208\n\
             Bytes scrubbed:   1308360704  (62.19%)\n",
        )
        .unwrap();
        let mut s = Shown {
            running: true,
            percent: Some(0),
            ..Shown::default()
        };
        s.follow(&running);
        assert_eq!(s.percent, Some(62));
        // Stopped by the person meanwhile: it does not begin to move again.
        s.running = false;
        s.percent = Some(10);
        s.follow(&running);
        assert_eq!(s.percent, Some(10));
        // An end is noted by the whole look only.
        s.running = true;
        s.follow(&scrub::parse("Status: finished\n").unwrap());
        assert_eq!((s.running, s.percent), (true, Some(10)));
    }

    /// A power cut is one compare, however often it happens; one that comes
    /// while both disks are compared starts that over, a restart does not.
    #[test]
    fn an_unclean_stop_is_compared_once() {
        let d = std::env::temp_dir().join(format!("alp-unclean-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let close = || forget(&d.join(OPEN));
        opening_at(&d, &d);
        assert_eq!(owed_at(&d, &d), None, "the first open");
        close();
        opening_at(&d, &d);
        assert_eq!(owed_at(&d, &d), None, "closed as it should be");
        // Twice cut off before anybody looked.
        opening_at(&d, &d);
        opening_at(&d, &d);
        assert_eq!(owed_at(&d, &d).as_deref(), Some("new"));
        // The check was made ready; restarted: it goes on.
        note(&d, UNCLEAN, "begun").unwrap();
        close();
        opening_at(&d, &d);
        assert_eq!(owed_at(&d, &d).as_deref(), Some("begun"));
        // Cut off again: from the beginning.
        opening_at(&d, &d);
        assert_eq!(owed_at(&d, &d).as_deref(), Some("new"));
        forget(&d.join(UNCLEAN));
        close();
        opening_at(&d, &d);
        assert_eq!(owed_at(&d, &d), None, "nothing owed after its end");
        fs::remove_dir_all(&d).unwrap();
    }

    /// A check was half way when the power went off (or a disk
    /// dropped out). What is wrong may be in the half it has read, so it must
    /// not go on from its place, in this alpd or after a restart.
    /// The system disk takes nothing when it should be noted (full, or a
    /// folder in the way): it is not forgotten, over a restart neither.
    #[test]
    fn an_unclean_stop_that_cannot_be_noted_is_not_forgotten() {
        let d = std::env::temp_dir().join(format!("alp-unclean-ram-{}", std::process::id()));
        let ram = d.join("ram");
        fs::create_dir_all(&ram).unwrap();
        let mark = d.join(UNCLEAN);
        note(&d, OPEN, "open").unwrap();
        fs::create_dir(&mark).unwrap();
        fs::write(mark.join("x"), "").unwrap();
        opening_at(&d, &ram);
        assert_eq!(owed_at(&d, &ram).as_deref(), Some("new"));
        // Still not: the next opening finds it as after a power cut.
        closed_at(&d, &ram);
        fs::remove_file(ram.join(UNCLEAN)).unwrap();
        opening_at(&d, &ram);
        assert_eq!(owed_at(&d, &ram).as_deref(), Some("new"));
        // There is room again.
        fs::remove_dir_all(&mark).unwrap();
        closed_at(&d, &ram);
        assert!(!d.join(OPEN).exists() && !ram.join(UNCLEAN).exists());
        assert_eq!(owed_at(&d, &ram).as_deref(), Some("new"));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_compare_never_goes_on_from_a_half_done_check() {
        let d = std::env::temp_dir().join(format!("alp-compare-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let (here, place) = (d.join("scrub.status.f"), d.join("pool-check.place"));
        let mut notes = Notes {
            pool: "f".into(),
            open: true,
            last: Some(1_000_000),
            ..Notes::default()
        };
        fs::write(&here, "half").unwrap();
        fs::write(&place, "half").unwrap();
        note(&d, UNCLEAN, "new").unwrap();
        from_the_start(&mut notes, &here, &place, &d).unwrap();
        assert!(!here.exists() && !place.exists());
        assert_eq!(owed_at(&d, &d).as_deref(), Some("begun"));
        let kept = fs::read_to_string(d.join("pool-check")).unwrap();
        for n in [notes.clone(), Notes::read(&kept, "f")] {
            // What btrfs itself still remembers makes no difference.
            for phase in [Phase::Never, Phase::Stopped, Phase::Finished] {
                let f = Facts {
                    status: scrub::Status {
                        phase,
                        repaired: 0,
                        lost: 0,
                        done_bytes: 1,
                        total_bytes: 2,
                        doubtful: false,
                    },
                    open: n.open,
                    wanted: true,
                    idle: true,
                    busy: false,
                };
                assert_eq!(scrub::next(f), Step::Start, "{phase:?}");
            }
        }
        // Not made ready: it stays owed.
        note(&d, UNCLEAN, "new").unwrap();
        assert!(from_the_start(&mut notes, &d, &place, &d).is_err());
        assert_eq!(owed_at(&d, &d).as_deref(), Some("new"));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_check_waits_only_while_a_disk_joins_or_leaves() {
        use crate::pool::{AddStep, Adding, Record};
        let at = |step| Record {
            lost: 0,
            fs_uuid: "f".into(),
            data_profile: "single".into(),
            members: vec!["a".into()],
            names: Vec::new(),
            encrypted: false,
            adding: step,
        };
        let add = |step| {
            Some(Adding {
                part: "b".into(),
                name: "New".into(),
                step,
                missed: true,
                replaces: None,
                out: false,
            })
        };
        assert!(waits_for_copy(&at(add(AddStep::Copy))));
        assert!(waits_for_copy(&at(add(AddStep::Leave))));
        assert!(waits_for_copy(&at(add(AddStep::Replace))));
        assert!(waits_for_copy(&at(add(AddStep::Alone))));
        assert!(!waits_for_copy(&at(add(AddStep::Check))));
        assert!(!waits_for_copy(&at(None)));
        assert!(stands_back(&at(add(AddStep::Copy)), false));
        assert!(!stands_back(&at(add(AddStep::Copy)), true));
        // An unclean stop meanwhile is noted; with one disk there is nothing
        // to compare.
        assert!(two_copies(&at(add(AddStep::Copy))));
        assert!(two_copies(&at(add(AddStep::Replace))));
        assert!(!two_copies(&at(add(AddStep::Leave))));
        assert!(!two_copies(&at(None)));
    }

    /// The buttons only leave word for the watch: no request looks at the
    /// disks or waits for a look.
    #[test]
    fn a_press_wakes_the_watch_and_waits_for_nothing() {
        let _look_goes_on = watch();
        ASKED.store(true, Ordering::Relaxed);
        *open(&SHOWN) = Some(Shown {
            running: true,
            ..Shown::default()
        });
        let t = Instant::now();
        let watcher = std::thread::spawn(wait);
        ask_stop();
        watcher.join().unwrap();
        assert!(t.elapsed() < EVERY / 2);
        assert!(!ASKED.load(Ordering::Relaxed) && STOPPED.swap(false, Ordering::Relaxed));
        *open(&SHOWN) = Some(Shown {
            running: true,
            ..Shown::default()
        });
        show_stopped(false);
        assert_eq!(json()["state"], json!("running"));
        show_stopped(true);
        let v = json();
        assert_eq!((&v["state"], &v["held"]), (&json!("none"), &json!(true)));
        *open(&SHOWN) = None;
        // No pool here: a check cannot be asked for.
        assert_eq!(ask().unwrap_err().key, "archive.not_open");
    }

    #[test]
    fn a_check_the_person_asked_for_does_not_wait() {
        let done = scrub::parse(
            "UUID:             0b0c\nStatus:           finished\nTotal to scrub:   8\nError summary:    no errors found\n",
        )
        .unwrap();
        let f = |open, busy| Facts {
            status: done,
            open,
            wanted: true,
            idle: false,
            busy,
        };
        let step = |f: Facts, asked, working, since| scrub::next(facts(f, asked, working, since));
        // Yesterday's check is no reason to wait, nor is a phone.
        assert_eq!(step(f(false, true), true, false, None), Step::Start);
        assert_eq!(step(f(false, true), false, false, None), Step::Wait);
        // An export is.
        assert_eq!(step(f(false, true), true, true, None), Step::Wait);
        // Just begun: not begun again.
        assert_eq!(step(f(false, false), true, false, Some(EVERY)), Step::Wait);
        // Its end is noted, not started over.
        assert_eq!(step(f(true, false), true, false, None), Step::Note);
    }

    #[test]
    fn notes_come_back_only_for_the_same_pool() {
        let n = Notes {
            pool: "aa".into(),
            open: true,
            last: Some(1_700_000_000),
            repaired: 3,
            lost: 1,
            writes: 35,
        };
        assert_eq!(Notes::read(&n.text(), "aa"), n);
        let other = Notes::read(&n.text(), "bb");
        assert_eq!((other.open, other.last, other.lost), (false, None, 0));
        assert_eq!(other.pool, "bb");
        let new = Notes::read("", "aa");
        assert_eq!(Notes::read(&new.text(), "aa"), new);
    }

    const NET: &str = "Inter-|   Receive  |  Transmit\n face |bytes packets|bytes packets\n\
    lo: 900000000 1 0 0 0 0 0 0 900000000 1 0 0 0 0 0 0\n\
  enp1s0: 1000 1 0 0 0 0 0 0 500 1 0 0 0 0 0 0\n";

    #[test]
    fn the_check_itself_is_not_other_work() {
        let a = Load::read("cpu  100 0 100 1000 0 0 0 0 0 0\ncpu0 1 1 1 1\n", NET).unwrap();
        assert_eq!((a.programs, a.all, a.net), (100, 1200, 1500));
        // The kernel and the disks work hard: the check, not a person.
        let check = Load::read("cpu  110 0 700 1000 390 0 0 0 0 0\n", NET).unwrap();
        assert!(!check.busy_since(&a, 60));
        // A program (face recognition, a film converted).
        let program = Load::read("cpu  500 0 100 1600 0 0 0 0 0 0\n", NET).unwrap();
        assert!(program.busy_since(&a, 60));
        // A phone uploads; what stays inside the computer does not count.
        let upload = Load {
            net: a.net + 60 * NET_BUSY,
            all: a.all + 6000,
            ..a
        };
        assert!(upload.busy_since(&a, 60));
        // The network card was unplugged: its counters are gone.
        assert!(
            !Load {
                net: 0,
                all: a.all + 6000,
                ..a
            }
            .busy_since(&a, 60)
        );
        assert_eq!(Load::read("", NET), None);
    }

    #[test]
    fn the_place_is_copied_whole() {
        let dir = std::env::temp_dir().join(format!("alp-pool-check-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (from, to) = (dir.join("scrub.status.aa"), dir.join("kept/place"));
        copy_place(&from, &to);
        assert!(!to.exists());
        fs::write(&from, "scrub status:1\naa:1|last_physical:5\n").unwrap();
        copy_place(&from, &to);
        assert_eq!(fs::read(&from).unwrap(), fs::read(&to).unwrap());
        fs::remove_dir_all(&dir).unwrap();
    }
}
