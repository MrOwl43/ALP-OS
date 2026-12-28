// SPDX-License-Identifier: AGPL-3.0-or-later
//! What ALP-OS does in the background now, in one list (ADR 0061, owner
//! 2026-12-22: nothing runs behind the person's back). The Home screen's
//! live panel shows it; how to report is in `docs/plans/0.3-live-panel.md`.
//!
//! ```
//! use alp_live::work::{self, Kind, Wait};
//! let w = work::begin(Kind::BackupDisk);
//! w.bytes(300, 1000); // or w.percent(30)
//! w.waits(Wait::Disk); // the line says what it waits for
//! w.goes_on();
//! w.done(); // or w.stopped() / w.failed(); dropped without one: failed
//! ```
//!
//! **No words go in here, by design.** A line is a [`Kind`], a [`State`], a
//! [`Wait`] and a percentage: no file, person, phone or disk name can get on
//! the panel, whatever a caller does. The Secret folder has no kind of its
//! own and must not get one: its work is "Moving files" and "Deleting files",
//! and no text or word names it.
//!
//! Reporting never fails, never blocks on a disk and writes nothing, so a
//! copy that runs for days may call it for every block.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::job::Meter;

/// How long a line stays after its work ended, so that it does not vanish
/// without a word.
pub const KEEP: Duration = Duration::from_secs(20);
/// The same for work that failed: long enough to be seen. What went wrong
/// is told by the usual messages, not here.
pub const KEEP_FAILED: Duration = Duration::from_secs(300);
/// The time left is worked out over this long, and shown only once the
/// speed was seen for [`SPEED_AFTER`].
const SPEED_OVER: Duration = Duration::from_secs(300);
const SPEED_AFTER: Duration = Duration::from_secs(30);
/// Speed samples closer together than this are not kept.
const SAMPLE_EVERY: Duration = Duration::from_secs(5);

macro_rules! kinds {
    ($($(#[$doc:meta])* $name:ident = $word:literal,)*) => {
        /// What kind of work. The order here is the order on the panel. Each
        /// needs the text `work.<word>` in `ui/live/i18n/en.json`.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        pub enum Kind { $($(#[$doc])* $name,)* }

        impl Kind {
            pub const ALL: &'static [Kind] = &[$(Kind::$name,)*];

            /// Its name in alpd's answer and in the text keys.
            pub fn word(self) -> &'static str {
                match self { $(Kind::$name => $word,)* }
            }
        }
    };
}

kinds! {
    /// Photos are arriving from a phone.
    PhoneBackup = "phone_backup",
    /// Looking through a disk before an import.
    ImportLook = "import_look",
    Import = "import",
    Export = "export",
    /// Files go from one place of the archive to another.
    MoveFiles = "move_files",
    DeleteFiles = "delete_files",
    /// The copy to a backup disk added in Settings.
    BackupDisk = "backup_disk",
    /// A backup disk that was being added leaves again.
    OneDisk = "one_disk",
    /// A disk is formatted or prepared, or an archive made on it.
    PrepareDisk = "prepare_disk",
    CheckDisk = "check_disk",
    /// An archive is opened, or opened again with its words.
    OpenArchive = "open_archive",
    /// An archive that was open is being encrypted.
    Encrypt = "encrypt",
    /// The check of all files for damage.
    DamageCheck = "damage_check",
    /// ALP-OS is being installed on a disk.
    Install = "install",
    UpdateCheck = "update_check",
    Update = "update",
    /// The graphics card's driver: download, build, install.
    GraphicsDriver = "graphics_driver",
    WifiDriver = "wifi_driver",
    /// The backup of ALP-OS settings and connected phones.
    SettingsBackup = "settings_backup",
    GalleryStart = "gallery_start",
    GalleryRestore = "gallery_restore",
    /// Smart search looks at photos.
    SmartSearch = "smart_search",
    /// Smart search is being turned on: the model server starts and the
    /// photo service is restarted to use it (alpd, ADR 0056).
    SmartSearchStart = "smart_search_start",
    Faces = "faces",
    /// Face recognition was turned off: what it made in the gallery is
    /// being removed (alpd, ADR 0052; can take long on a big gallery).
    FacesOff = "faces_off",
    /// Dates, places and small pictures of new photos.
    GalleryPhotos = "gallery_photos",
    GalleryVideos = "gallery_videos",
    /// The gallery takes in what was imported.
    GalleryImports = "gallery_imports",
    /// A copy of the gallery's own data on the archive.
    GalleryBackup = "gallery_backup",
    /// The gallery's own housekeeping.
    GalleryCare = "gallery_care",
    /// The list behind the Files page is read for the first time.
    FileList = "file_list",
}

/// What work waits for (text `work.wait.<word>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// The graphics card is not ready (no driver yet, or in use).
    GraphicsCard,
    /// Nobody uses the computer: this kind of work comes last.
    Quiet,
    /// A disk is not connected.
    Disk,
    Internet,
    /// More free room.
    Room,
    /// Something else ALP-OS does first.
    OtherWork,
    /// A restart of the computer.
    Restart,
}

impl Wait {
    pub const ALL: &'static [Wait] = &[
        Wait::GraphicsCard,
        Wait::Quiet,
        Wait::Disk,
        Wait::Internet,
        Wait::Room,
        Wait::OtherWork,
        Wait::Restart,
    ];

    pub fn word(self) -> &'static str {
        match self {
            Wait::GraphicsCard => "graphics_card",
            Wait::Quiet => "quiet",
            Wait::Disk => "disk",
            Wait::Internet => "internet",
            Wait::Room => "room",
            Wait::OtherWork => "other_work",
            Wait::Restart => "restart",
        }
    }
}

/// How the work stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    /// Goes on by itself when what it waits for is there.
    Waiting(Wait),
    /// Somebody paused it; it goes on when they say so.
    Paused,
    /// Asked to stop, still finishing its last step.
    Stopping,
    Done,
    /// Ended early because somebody asked; what is done stays.
    Stopped,
    Failed,
}

impl State {
    fn ended(self) -> bool {
        matches!(self, State::Done | State::Stopped | State::Failed)
    }

    fn word(self) -> &'static str {
        match self {
            State::Running => "running",
            State::Waiting(_) => "waiting",
            State::Paused => "paused",
            State::Stopping => "stopping",
            State::Done => "done",
            State::Stopped => "stopped",
            State::Failed => "failed",
        }
    }

    fn keep(self) -> Duration {
        if self == State::Failed {
            KEEP_FAILED
        } else {
            KEEP
        }
    }
}

/// One line of the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    pub kind: Kind,
    pub state: State,
    /// Only when it is really known.
    pub percent: Option<u8>,
    pub seconds_left: Option<u64>,
}

impl Line {
    pub fn new(kind: Kind, state: State) -> Self {
        Self {
            kind,
            state,
            percent: None,
            seconds_left: None,
        }
    }

    pub fn running(kind: Kind) -> Self {
        Self::new(kind, State::Running)
    }

    pub fn percent(self, percent: Option<u64>) -> Self {
        Self {
            percent: percent.map(|p| p.min(100) as u8),
            ..self
        }
    }

    pub fn left(self, seconds_left: Option<u64>) -> Self {
        Self {
            seconds_left,
            ..self
        }
    }

    fn json(&self) -> Value {
        let working = self.state == State::Running;
        json!({
            "kind": self.kind.word(),
            "state": self.state.word(),
            "waits_for": match self.state {
                State::Waiting(w) => Some(w.word()),
                _ => None,
            },
            "percent": self.percent.filter(|_| !self.state.ended()),
            "seconds_left": self.seconds_left.filter(|_| working),
        })
    }
}

/// Percent done; `None` when the whole is not known. 100 only when it is
/// all there.
pub fn percent_of(done: u64, all: u64) -> Option<u64> {
    (all > 0).then(|| (u128::from(done.min(all)) * 100 / u128::from(all)) as u64)
}

/// Work reported by the part that does it.
#[derive(Debug)]
struct Report {
    id: u64,
    line: Line,
    ended: Option<Instant>,
    /// For the time left: the speed since it last began to run.
    meter: Meter,
    since: Instant,
    sampled: Option<Instant>,
}

/// Work alpd sees by looking, and when it ended.
#[derive(Debug)]
struct Looked {
    line: Line,
    ended: Option<Instant>,
}

#[derive(Debug)]
struct Board {
    next: u64,
    reports: Vec<Report>,
    looked: BTreeMap<Kind, Looked>,
}

static BOARD: Mutex<Board> = Mutex::new(Board::new());

fn board() -> MutexGuard<'static, Board> {
    BOARD.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Board {
    const fn new() -> Self {
        Self {
            next: 1,
            reports: Vec::new(),
            looked: BTreeMap::new(),
        }
    }

    fn begin(&mut self, kind: Kind, now: Instant) -> u64 {
        let id = self.next;
        self.next += 1;
        // What the last one of this kind came to is old news.
        self.reports
            .retain(|r| r.line.kind != kind || r.ended.is_none());
        self.reports.push(Report {
            id,
            line: Line::running(kind),
            ended: None,
            meter: Meter::new(SPEED_OVER),
            since: now,
            sampled: None,
        });
        id
    }

    fn set(&mut self, id: u64, f: impl FnOnce(&mut Report)) {
        if let Some(r) = self
            .reports
            .iter_mut()
            .find(|r| r.id == id && r.ended.is_none())
        {
            f(r);
        }
    }

    /// The panel's lines: what was reported, then what alpd `found` by
    /// looking, one line for each kind. `found` may also say how something
    /// ended: that shows only if its work was seen here before.
    fn look(&mut self, found: &[Line], now: Instant) -> Vec<Line> {
        let old = |s: State, at: Option<Instant>| {
            at.is_some_and(|t| now.saturating_duration_since(t) >= s.keep())
        };
        self.reports.retain(|r| !old(r.line.state, r.ended));
        // Gone without an end (the photo service was turned off): no word
        // about how it ended, because nobody knows.
        self.looked
            .retain(|k, l| l.ended.is_some() || found.iter().any(|f| f.kind == *k));
        for f in found {
            if f.state.ended() {
                if let Some(l) = self.looked.get_mut(&f.kind)
                    && l.ended.is_none()
                {
                    l.line = *f;
                    l.ended = Some(now);
                }
            } else {
                self.looked.insert(
                    f.kind,
                    Looked {
                        line: *f,
                        ended: None,
                    },
                );
            }
        }
        self.looked.retain(|_, l| !old(l.line.state, l.ended));

        let mut all: BTreeMap<Kind, Line> = self.looked.iter().map(|(k, l)| (*k, l.line)).collect();
        // Reported work knows more than a look. Two of a kind: the newest,
        // but one that works before one that ended.
        for ended in [true, false] {
            let mut of: Vec<_> = self
                .reports
                .iter()
                .filter(|r| r.ended.is_some() == ended)
                .collect();
            of.sort_by_key(|r| r.ended);
            for r in of {
                let works = all
                    .get(&r.line.kind)
                    .is_some_and(|l| ended && !l.state.ended());
                if !works {
                    all.insert(r.line.kind, r.line);
                }
            }
        }
        all.into_values().collect()
    }
}

/// Work that runs now. Keep it as long as the work does and end it with
/// [`Work::done`], [`Work::stopped`] or [`Work::failed`]; one that is
/// dropped (an early return, a panic) counts as failed, so no line stays.
#[derive(Debug)]
#[must_use = "the line goes away when this is dropped"]
pub struct Work {
    id: u64,
}

/// Work of this kind starts.
pub fn begin(kind: Kind) -> Work {
    Work {
        id: board().begin(kind, Instant::now()),
    }
}

impl Work {
    fn set(&self, f: impl FnOnce(&mut Report)) {
        board().set(self.id, f);
    }

    /// How far it is. Leave it out when it is not known: a wrong bar is
    /// worse than none.
    pub fn percent(&self, percent: u64) {
        self.set(|r| {
            r.line.percent = Some(percent.min(100) as u8);
            // The time left came from an amount, which is not told any more.
            r.line.seconds_left = None;
        });
    }

    /// The same from an amount (bytes, files); also gives the time left.
    pub fn bytes(&self, done: u64, all: u64) {
        let now = Instant::now();
        self.set(|r| r.amount(done, all, now));
    }

    /// It cannot go on now; it does by itself later.
    pub fn waits(&self, what: Wait) {
        self.set(|r| r.rest(State::Waiting(what)));
    }

    pub fn paused(&self) {
        self.set(|r| r.rest(State::Paused));
    }

    /// Asked to stop, not stopped yet.
    pub fn stopping(&self) {
        self.set(|r| r.rest(State::Stopping));
    }

    /// Working again after [`Work::waits`] or [`Work::paused`].
    pub fn goes_on(&self) {
        self.set(|r| {
            if r.line.state != State::Running {
                r.line.state = State::Running;
                r.since = Instant::now();
            }
        });
    }

    pub fn done(self) {
        self.end(State::Done);
    }

    /// Ended early because somebody asked.
    pub fn stopped(self) {
        self.end(State::Stopped);
    }

    /// Say what went wrong in the usual way too (an error of the job, an
    /// event): the panel only says that it did not finish.
    pub fn failed(self) {
        self.end(State::Failed);
    }

    fn end(&self, how: State) {
        self.set(|r| {
            r.line.state = how;
            r.ended = Some(Instant::now());
        });
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        // Nothing to do after `done` and the others: it has ended.
        self.end(State::Failed);
    }
}

impl Report {
    fn rest(&mut self, s: State) {
        self.line.state = s;
        self.line.seconds_left = None;
        self.meter = Meter::new(SPEED_OVER);
        self.sampled = None;
    }

    fn amount(&mut self, done: u64, all: u64, now: Instant) {
        self.line.percent = percent_of(done, all).map(|p| p as u8);
        if all == 0 {
            self.line.seconds_left = None;
        }
        if self.line.state != State::Running
            || self
                .sampled
                .is_some_and(|t| now.saturating_duration_since(t) < SAMPLE_EVERY)
        {
            return;
        }
        self.sampled = Some(now);
        let at = now.saturating_duration_since(self.since);
        self.meter.add(at, done);
        self.line.seconds_left = self
            .meter
            .speed()
            .filter(|s| *s > 0 && at >= SPEED_AFTER && all > 0)
            .map(|s| all.saturating_sub(done).div_ceil(s));
    }
}

/// For `state.work` (a signed-in screen only): the reported work and what
/// alpd `found` by looking.
pub fn json(found: &[Line]) -> Value {
    let lines = board().look(found, Instant::now());
    Value::Array(lines.iter().map(Line::json).collect())
}

/// Work done by a service of its own, which cannot call [`begin`]: it is on
/// the panel while its unit runs. Only services that run and end; one that
/// always runs is not work.
pub const UNITS: &[(Kind, &str)] = &[(Kind::Faces, "alp-faces-sync.service")];

/// Does this system service run now? systemd gives every running service
/// its own control group, so this is one look at a folder and starts no
/// program.
pub fn unit_runs(unit: &str) -> bool {
    unit_in(Path::new("/sys/fs/cgroup/system.slice"), unit)
}

fn unit_in(slice: &Path, unit: &str) -> bool {
    std::fs::read_to_string(slice.join(unit).join("cgroup.events"))
        .is_ok_and(|t| t.lines().any(|l| l == "populated 1"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: u64) -> impl Fn(Instant) -> Instant {
        move |t| t + Duration::from_secs(s)
    }

    #[test]
    fn a_report_shows_until_a_little_after_its_end() {
        let t = Instant::now();
        let mut b = Board::new();
        let id = b.begin(Kind::BackupDisk, t);
        b.set(id, |r| r.line.percent = Some(40));
        let l = b.look(&[], t);
        assert_eq!(
            (l.len(), l[0].percent, l[0].state),
            (1, Some(40), State::Running)
        );
        b.set(id, |r| r.rest(State::Waiting(Wait::Disk)));
        assert_eq!(
            b.look(&[], t)[0].json(),
            json!({"kind": "backup_disk", "state": "waiting", "waits_for": "disk",
                   "percent": 40, "seconds_left": null})
        );
        b.set(id, |r| {
            r.line.state = State::Done;
            r.ended = Some(t);
        });
        // An ended one takes no more changes.
        b.set(id, |r| r.line.state = State::Running);
        assert_eq!(b.look(&[], at(19)(t))[0].json()["state"], "done");
        assert_eq!(b.look(&[], at(19)(t))[0].json()["percent"], Value::Null);
        assert!(b.look(&[], at(20)(t)).is_empty());
        assert!(b.reports.is_empty(), "nothing piles up");
    }

    #[test]
    fn a_dropped_one_failed_and_a_new_one_takes_its_line() {
        let find = || {
            json(&[])
                .as_array()
                .unwrap()
                .iter()
                .find(|l| l["kind"] == "graphics_driver")
                .map(|l| l["state"].clone())
        };
        fn early() -> Option<()> {
            let _w = begin(Kind::GraphicsDriver);
            None?;
            Some(())
        }
        early();
        assert_eq!(find(), Some(json!("failed")));
        let w = begin(Kind::GraphicsDriver);
        assert_eq!(find(), Some(json!("running")));
        w.done();
        assert_eq!(find(), Some(json!("done")));
    }

    #[test]
    fn what_alpd_finds_ends_only_when_it_was_seen() {
        let t = Instant::now();
        let mut b = Board::new();
        let done = Line::new(Kind::Import, State::Done);
        // An import that ended before anybody looked is no news.
        assert!(b.look(&[done], t).is_empty());
        b.look(&[Line::running(Kind::Import)], t);
        assert_eq!(b.look(&[done], t)[0].state, State::Done);
        assert_eq!(b.look(&[done], at(10)(t))[0].state, State::Done);
        // alpd still remembers the import; its line goes all the same.
        assert!(b.look(&[done], at(30)(t)).is_empty());
        assert!(b.look(&[done], at(31)(t)).is_empty());
        // Gone without an end: no word.
        b.look(&[Line::running(Kind::GalleryPhotos)], t);
        assert!(b.look(&[], t).is_empty());
        // A failure stays longer.
        b.look(&[Line::running(Kind::Export)], t);
        let bad = Line::new(Kind::Export, State::Failed);
        b.look(&[bad], t);
        assert_eq!(b.look(&[bad], at(200)(t)).len(), 1);
        assert!(b.look(&[bad], at(300)(t)).is_empty());
    }

    #[test]
    fn one_line_for_each_kind_and_a_steady_order() {
        let t = Instant::now();
        let mut b = Board::new();
        let a = b.begin(Kind::SmartSearch, t);
        b.set(a, |r| r.rest(State::Waiting(Wait::GraphicsCard)));
        let found = [
            Line::running(Kind::GalleryPhotos),
            // The photo service's own queue; the report knows better.
            Line::running(Kind::SmartSearch),
            Line::running(Kind::Import),
        ];
        let l = b.look(&found, t);
        let kinds: Vec<Kind> = l.iter().map(|l| l.kind).collect();
        assert_eq!(
            kinds,
            [Kind::Import, Kind::SmartSearch, Kind::GalleryPhotos]
        );
        assert_eq!(l[1].state, State::Waiting(Wait::GraphicsCard));
        // Two at once: the one that still works, in either order.
        let c = b.begin(Kind::SmartSearch, t);
        b.set(c, |r| {
            r.line.state = State::Failed;
            r.ended = Some(t);
        });
        assert_eq!(b.look(&[], t)[0].state, State::Waiting(Wait::GraphicsCard));
    }

    #[test]
    fn the_time_left_comes_from_the_speed() {
        let t = Instant::now();
        let mut b = Board::new();
        let id = b.begin(Kind::BackupDisk, t);
        let tb = 1_000_000_000_000u64;
        for s in 0..=60u64 {
            b.set(id, |r| r.amount(s * 100_000_000, 2 * tb, at(s)(t)));
        }
        let l = b.look(&[], t)[0];
        // 2 TB at 100 MB/s, a minute in.
        assert_eq!((l.percent, l.seconds_left), (Some(0), Some(19_940)));
        assert!(b.reports[0].sampled.is_some());
        // Waiting: no guess, and none from before the wait.
        b.set(id, |r| r.rest(State::Waiting(Wait::Quiet)));
        assert_eq!(b.look(&[], t)[0].seconds_left, None);
        assert_eq!(percent_of(u64::MAX - 1, u64::MAX), Some(99));
        assert_eq!((percent_of(5, 0), percent_of(9, 5)), (None, Some(100)));
    }

    #[test]
    fn every_kind_and_wait_has_its_text_and_none_is_secret() {
        let texts: Value =
            serde_json::from_str(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        let words = Kind::ALL.iter().map(|k| format!("work.{}", k.word()));
        let waits = Wait::ALL.iter().map(|w| format!("work.wait.{}", w.word()));
        for key in words.chain(waits) {
            let text = texts[&key].as_str().unwrap_or_default();
            assert!(!text.is_empty(), "{key} is missing in en.json");
            for bad in ["secret", "hidden", "private"] {
                assert!(!text.to_lowercase().contains(bad), "{key}");
                assert!(!key.contains(bad), "{key}");
            }
            assert!(!text.contains('{'), "{key}: a line has no names in it");
        }
    }

    #[test]
    fn a_unit_runs_while_its_group_has_a_program() {
        let d = std::env::temp_dir().join(format!("alp-work-{}", std::process::id()));
        let unit = d.join("a.service");
        std::fs::create_dir_all(&unit).unwrap();
        assert!(!unit_in(&d, "a.service"));
        std::fs::write(unit.join("cgroup.events"), "populated 1\nfrozen 0\n").unwrap();
        assert!(unit_in(&d, "a.service"));
        std::fs::write(unit.join("cgroup.events"), "populated 0\nfrozen 0\n").unwrap();
        assert!(!unit_in(&d, "a.service"));
        assert!(!unit_in(&d, "b.service"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
