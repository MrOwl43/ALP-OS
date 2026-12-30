// SPDX-License-Identifier: AGPL-3.0-or-later
//! `state.work`: everything alpd knows is running, for the live panel on
//! Home (ADR 0061). New work reports to [`alp_live::work`]; the jobs that
//! were there before keep their own answers, and are only read here. The
//! photo service's own queues are asked for while somebody looks.
//!
//! What comes out holds no names and no numbers of files (`work`'s rule).

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use alp_live::work::{self, Kind, Line, State, Wait, percent_of};
use alp_live::{export, immich, immich_restore, importjob, index, poolcheck};
use serde_json::Value;

use super::{Job, Live, lock};
use crate::{live_files, live_install};

/// The photo service is asked about its queues this often, and only while
/// a signed-in screen asked for the state in the last [`WATCHED`].
const QUEUES_EVERY: Duration = Duration::from_secs(5);
const WATCHED: Duration = Duration::from_secs(20);
/// Older answers say nothing about now.
const QUEUES_OLD: Duration = Duration::from_secs(30);
/// A queue must be busy for this many looks to be shown and idle for as many
/// to be over: the photo service has many small jobs that take a moment.
const LOOKS: u8 = 2;
/// Photos that came from a phone are "arriving" for this long.
const ARRIVING: Duration = Duration::from_secs(60);

/// A service that found nothing to do ends within this: no line for it.
const UNIT_AFTER: Duration = Duration::from_secs(10);

/// Since when each running service of [`work::UNITS`] was seen.
static UNITS_SINCE: Mutex<BTreeMap<&'static str, Instant>> = Mutex::new(BTreeMap::new());
/// The last time a signed-in screen asked.
static ASKED: Mutex<Option<Instant>> = Mutex::new(None);
static QUEUES: Mutex<Queues> = Mutex::new(Queues {
    kinds: BTreeMap::new(),
    at: None,
    missed: 0,
});
static ARRIVALS: Mutex<Arrivals> = Mutex::new(Arrivals {
    count: None,
    rose: None,
    imported: None,
});

/// The panel's kind for a job of alpd by its id. `None`: a job with a page
/// of its own that stays in front of Home until it ends (switching off,
/// "Delete everything"), or an answer the person waits for (joining Wi-Fi).
fn kind_of(job: &str) -> Option<Kind> {
    Some(match job {
        "archive.create" | "disk.prepare" | "disk.format" | "disk.add" => Kind::PrepareDisk,
        "disk.leave" | "disk.alone" => Kind::OneDisk,
        "archive.reopen" | "archive.recover" => Kind::OpenArchive,
        "archive.encrypt" => Kind::Encrypt,
        "disk.check" => Kind::CheckDisk,
        "driver.install" => Kind::WifiDriver,
        "update.check" => Kind::UpdateCheck,
        "update.apply" => Kind::Update,
        _ => return None,
    })
}

fn of_job(j: &Job) -> Option<Line> {
    let state = match j.state {
        "running" => State::Running,
        "cancelling" => State::Stopping,
        "done" => State::Done,
        "cancelled" => State::Stopped,
        _ => State::Failed,
    };
    Some(
        Line::new(kind_of(j.id)?, state)
            .percent(j.percent.map(u64::from))
            .left(j.seconds_left),
    )
}

/// An import or export from its own answer. `look`: the kind of its first
/// part, when it has one.
fn of_copy(v: &Value, look: Option<Kind>, copy: Kind) -> Vec<Line> {
    let n = |k: &str| v[k].as_u64().unwrap_or(0);
    let both = |s: State| {
        look.into_iter()
            .chain([copy])
            .map(|k| Line::new(k, s))
            .collect()
    };
    match v["phase"].as_str() {
        Some("looking") => look.map(Line::running).into_iter().collect(),
        // Looked through; waits for the person's yes.
        Some("found") => look
            .map(|k| Line::new(k, State::Done))
            .into_iter()
            .collect(),
        Some("running") => vec![
            Line::running(copy)
                .percent(
                    percent_of(n("bytes"), n("all_bytes"))
                        .or_else(|| percent_of(n("files"), n("all_files"))),
                )
                .left(v["seconds_left"].as_u64()),
        ],
        Some("done") => both(State::Done),
        Some("stopped") => {
            let asked = v["error"]["key"]
                .as_str()
                .is_some_and(|k| k.ends_with(".stopped"));
            both(if asked { State::Stopped } else { State::Failed })
        }
        _ => Vec::new(),
    }
}

fn of_check(v: &Value) -> Option<Line> {
    let state = match v["state"].as_str()? {
        "running" => State::Running,
        // Stopped, and only a press goes on: nothing is at work.
        "paused" if v["goes_on"] == true => State::Waiting(Wait::Quiet),
        "paused" => return None,
        // Damage it found is told by the usual alert.
        _ => State::Done,
    };
    Some(Line::new(Kind::DamageCheck, state).percent(v["percent"].as_u64()))
}

fn of_install(v: &Value) -> Option<Line> {
    let j = &v["job"];
    let state = if j["running"].as_bool()? {
        State::Running
    } else if j["result"] == "ok" {
        State::Done
    } else {
        State::Failed
    };
    Some(Line::new(Kind::Install, state).percent(j["percent"].as_u64()))
}

/// The gallery's start and its coming back from the archive, from
/// `state.immich`. `unpacked`: how far its programs are unpacked.
fn of_gallery(v: &Value, unpacked: Option<u64>) -> Vec<Line> {
    let restoring = v["restoring"] == true;
    match v["state"].as_str() {
        // Asked first: nothing runs until the answer.
        Some("starting") if v["restore_ask"] == true => Vec::new(),
        Some("starting") if restoring => vec![Line::running(Kind::GalleryRestore)],
        Some("starting") if v["stuck"] != true => {
            vec![Line::running(Kind::GalleryStart).percent(unpacked)]
        }
        // Up, but it cannot be opened yet (no family sign-in): Home still
        // says "Starting your gallery", so this does too.
        Some("ready") if v["gallery_url"].is_null() => vec![Line::running(Kind::GalleryStart)],
        Some("ready") => vec![
            Line::new(Kind::GalleryStart, State::Done),
            Line::new(Kind::GalleryRestore, State::Done),
        ],
        Some("failed") => vec![Line::new(Kind::GalleryStart, State::Failed)],
        _ => Vec::new(),
    }
}

/// The photo service's queues by the panel's kinds (names from its v3.3.3
/// API, `QueueName`). One it adds later counts as housekeeping.
fn kind_of_queue(name: &str) -> Kind {
    match name {
        "metadataExtraction" | "sidecar" | "thumbnailGeneration" | "editor" => Kind::GalleryPhotos,
        "videoConversion" => Kind::GalleryVideos,
        "library" => Kind::GalleryImports,
        "smartSearch" | "ocr" => Kind::SmartSearch,
        "faceDetection" | "facialRecognition" => Kind::Faces,
        "backupDatabase" => Kind::GalleryBackup,
        _ => Kind::GalleryCare,
    }
}

#[derive(Debug)]
struct Queue {
    state: State,
    /// Looks in a row it was busy, or idle since it was shown.
    busy: u8,
    idle: u8,
    shown: bool,
}

#[derive(Debug, Default)]
struct Queues {
    kinds: BTreeMap<Kind, Queue>,
    /// The last answer, and how many questions had none since.
    at: Option<Instant>,
    missed: u8,
}

impl Queues {
    /// One answer of `GET /queues`.
    fn look(&mut self, answer: &Value) {
        // An error is not "nothing to do" (audit K005-01).
        if !answer.is_array() {
            return self.no_answer();
        }
        if self.at.is_some_and(|t| t.elapsed() > QUEUES_OLD) {
            // Nobody looked for a while: counted from here (K005-02).
            self.kinds.clear();
        }
        (self.at, self.missed) = (Some(Instant::now()), 0);
        let mut now: BTreeMap<Kind, State> = BTreeMap::new();
        for q in answer.as_array().into_iter().flatten() {
            let n = |k: &str| q["statistics"][k].as_u64().unwrap_or(0);
            let state = if n("active") > 0 {
                State::Running
            } else if n("waiting") == 0 && n("paused") == 0 {
                continue;
            } else if q["isPaused"] == true {
                State::Paused
            } else {
                State::Running
            };
            let kind = kind_of_queue(q["name"].as_str().unwrap_or_default());
            let s = now.entry(kind).or_insert(state);
            if state == State::Running {
                *s = state;
            }
        }
        for (kind, state) in &now {
            let q = self.kinds.entry(*kind).or_insert(Queue {
                state: *state,
                busy: 0,
                idle: 0,
                shown: false,
            });
            q.busy = q.busy.saturating_add(1);
            // One that is told as over begins like a new one: a short job
            // meanwhile does not turn it back.
            if q.idle >= LOOKS && q.busy < LOOKS {
                continue;
            }
            q.state = *state;
            q.idle = 0;
            q.shown |= q.busy >= LOOKS;
        }
        self.kinds.retain(|kind, q| {
            if now.contains_key(kind) {
                return true;
            }
            q.busy = 0;
            q.idle = q.idle.saturating_add(1);
            // Its end is told for a while (`work` keeps what it needs).
            q.shown && q.idle < LOOKS + 10
        });
    }

    /// What it did is still told for a moment (audit K005-04).
    fn no_answer(&mut self) {
        self.missed = self.missed.saturating_add(1);
        if self.missed > LOOKS {
            self.kinds.clear();
        }
    }

    fn lines(&self) -> Vec<Line> {
        if self.at.is_none_or(|t| t.elapsed() > QUEUES_OLD) {
            return Vec::new();
        }
        self.kinds
            .iter()
            .filter(|(_, q)| q.shown)
            .map(|(k, q)| {
                Line::new(
                    *k,
                    if q.idle >= LOOKS {
                        State::Done
                    } else {
                        q.state
                    },
                )
            })
            .collect()
    }
}

/// Are photos arriving from a phone? The photo service does not say who is
/// uploading, so the number of photos tells: it grows, and not because of
/// an import. One large video shows only when it is there.
#[derive(Debug)]
struct Arrivals {
    count: Option<u64>,
    rose: Option<Instant>,
    imported: Option<Instant>,
}

impl Arrivals {
    fn look(&mut self, count: Option<u64>, importing: bool, now: Instant) {
        if importing {
            self.imported = Some(now);
        }
        // 0 is also "could not be read".
        let count = count.filter(|n| *n > 0);
        let import = self
            .imported
            .is_some_and(|t| now.saturating_duration_since(t) < ARRIVING);
        if let (Some(old), Some(new)) = (self.count, count)
            && new > old
            && !import
        {
            self.rose = Some(now);
        }
        self.count = count;
    }

    fn line(&self, now: Instant) -> Option<Line> {
        self.rose
            .is_some_and(|t| now.saturating_duration_since(t) < ARRIVING)
            .then(|| Line::running(Kind::PhoneBackup))
    }
}

/// The background refresh read the number of photos (`None`: no answer).
pub(super) fn photos(count: Option<u64>) {
    let importing = importjob::working()
        || lock(&QUEUES)
            .lines()
            .iter()
            // Not its "done", which stays for a while (audit K005-03).
            .any(|l| l.kind == Kind::GalleryImports && l.state == State::Running);
    lock(&ARRIVALS).look(count, importing, Instant::now());
}

/// Background: the photo service's queues, only while somebody looks.
pub(super) fn watch(ready: impl Fn() -> bool + Send + 'static) {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(QUEUES_EVERY);
            let watched = lock(&ASKED).is_some_and(|t| t.elapsed() < WATCHED);
            if !watched {
                continue;
            }
            // Off or starting: nothing is known.
            if !ready() {
                lock(&QUEUES).kinds.clear();
                continue;
            }
            match immich::queues() {
                Some(v) => lock(&QUEUES).look(&v),
                None => lock(&QUEUES).no_answer(),
            }
        }
    });
}

impl Live {
    /// `state.work`, for a signed-in screen only.
    pub(super) fn work_json(&self, immich: &Value) -> Value {
        let now = Instant::now();
        let before = lock(&ASKED).replace(now);
        if before.is_none_or(|t| now.saturating_duration_since(t) > WATCHED) {
            // Nobody looked: a service may have ended and begun since.
            lock(&UNITS_SINCE).clear();
        }
        let mut found = lock(&QUEUES).lines();
        for slot in [&self.archive_job, &self.driver_job] {
            found.extend(lock(slot).as_ref().and_then(of_job));
        }
        found.extend(lock(&self.update).job.as_ref().and_then(of_job));
        found.extend(of_copy(
            &importjob::json(),
            Some(Kind::ImportLook),
            Kind::Import,
        ));
        found.extend(of_copy(&export::json(), None, Kind::Export));
        found.extend(of_check(&poolcheck::json()));
        found.extend(of_install(&live_install::state_json()));
        if index::is_open() {
            let unpacked = (immich["state"] == "starting")
                .then(immich::load_now)
                .flatten()
                .filter(immich::load_busy)
                .and_then(|l| immich::load_percent(&l));
            found.extend(of_gallery(immich, unpacked));
            if immich_restore::backing_up() {
                found.push(Line::running(Kind::GalleryBackup));
            }
            if live_files::reading_first() {
                found.push(Line::running(Kind::FileList));
            }
            found.extend(lock(&ARRIVALS).line(now));
        }
        for (kind, unit) in work::UNITS {
            // Asked first: systemd can take a while, and others ask too.
            let runs = work::unit_runs(unit);
            let mut since = lock(&UNITS_SINCE);
            if !runs {
                since.remove(unit);
            } else if since.entry(unit).or_insert(now).elapsed() >= UNIT_AFTER {
                found.push(Line::running(*kind));
            }
        }
        work::json(&found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn q(name: &str, active: u64, waiting: u64, paused: bool) -> Value {
        json!({"name": name, "isPaused": paused, "statistics": {"active": active,
            "completed": 0, "delayed": 0, "failed": 3, "paused": if paused { waiting } else { 0 },
            "waiting": if paused { 0 } else { waiting }}})
    }

    #[test]
    fn jobs_become_lines() {
        let mut j = Job::start("disk.format", "erasing", "Erasing SANDISK (sdb)…", Some(30));
        let l = of_job(&j).unwrap();
        assert_eq!(
            (l.kind, l.state, l.percent),
            (Kind::PrepareDisk, State::Running, Some(30))
        );
        j.state = "cancelling";
        assert_eq!(of_job(&j).unwrap().state, State::Stopping);
        for (s, want) in [
            ("done", State::Done),
            ("cancelled", State::Stopped),
            ("failed", State::Failed),
        ] {
            j.state = s;
            assert_eq!(of_job(&j).unwrap().state, want);
        }
        // Their own page stays in front of Home.
        for id in ["power.off", "power.restart", "reset", "wifi.connect"] {
            assert_eq!(kind_of(id), None, "{id}");
        }
    }

    #[test]
    fn an_import_has_two_parts_and_no_names() {
        let look = Some(Kind::ImportLook);
        let phase = |p: &str, key: Option<&str>| {
            of_copy(
                &json!({"phase": p, "label": "FAMILY PHOTOS", "bytes": 250, "all_bytes": 1000,
                    "files": 1, "all_files": 2, "seconds_left": 9,
                    "error": key.map(|k| json!({"key": k, "message": "m"}))}),
                look,
                Kind::Import,
            )
        };
        assert_eq!(phase("looking", None), [Line::running(Kind::ImportLook)]);
        assert_eq!(
            phase("running", None),
            [Line::running(Kind::Import).percent(Some(25)).left(Some(9))]
        );
        assert!(
            phase("stopped", Some("import.stopped"))
                .iter()
                .all(|l| l.state == State::Stopped)
        );
        assert!(
            phase("stopped", Some("import.unplugged"))
                .iter()
                .all(|l| l.state == State::Failed)
        );
        assert!(phase("none", None).is_empty());
        let answer = work::json(&phase("running", None)).to_string();
        assert!(!answer.contains("FAMILY"), "{answer}");
    }

    #[test]
    fn the_check_waits_for_quiet() {
        let l = |s: &str| of_check(&json!({"state": s, "percent": 12, "lost": 0})).unwrap();
        assert_eq!(l("running").state, State::Running);
        let paused = |on: bool| of_check(&json!({"state": "paused", "percent": 12, "goes_on": on}));
        let waits = paused(true).unwrap();
        assert_eq!(waits.state, State::Waiting(Wait::Quiet));
        assert_eq!(waits.percent, Some(12));
        // Only a press goes on with it: nothing is at work.
        assert_eq!(paused(false), None);
        assert_eq!(l("none").state, State::Done);
        assert_eq!(of_check(&Value::Null), None);
    }

    #[test]
    fn the_gallery_starts_or_comes_back() {
        let g = |v: Value| of_gallery(&v, Some(40));
        assert_eq!(
            g(json!({"state": "starting", "restoring": false, "stuck": false})),
            [Line::running(Kind::GalleryStart).percent(Some(40))]
        );
        assert_eq!(
            g(json!({"state": "starting", "restoring": true})),
            [Line::running(Kind::GalleryRestore)]
        );
        // Not started: a question waits, or it is stuck (a message says so).
        assert!(g(json!({"state": "starting", "restoring": true, "restore_ask": true})).is_empty());
        assert!(g(json!({"state": "starting", "stuck": true})).is_empty());
        assert!(g(json!({"state": "off"})).is_empty());
        assert_eq!(
            g(json!({"state": "ready", "gallery_url": null})),
            [Line::running(Kind::GalleryStart)]
        );
        assert_eq!(
            g(json!({"state": "ready", "gallery_url": "http://127.0.0.1:8412"}))[0].state,
            State::Done
        );
    }

    #[test]
    fn short_queue_jobs_do_not_flicker() {
        let mut s = Queues::default();
        let busy = json!([
            q("thumbnailGeneration", 2, 90, false),
            q("search", 0, 0, false)
        ]);
        let idle = json!([q("thumbnailGeneration", 0, 0, false)]);
        s.look(&busy);
        assert!(s.lines().is_empty(), "seen once only");
        s.look(&busy);
        assert_eq!(s.lines(), [Line::running(Kind::GalleryPhotos)]);
        s.look(&idle);
        assert_eq!(s.lines(), [Line::running(Kind::GalleryPhotos)]);
        s.look(&idle);
        assert_eq!(s.lines(), [Line::new(Kind::GalleryPhotos, State::Done)]);
        for _ in 0..20 {
            s.look(&idle);
        }
        assert!(s.kinds.is_empty());
        // One short job never shows.
        s.look(&json!([q("backgroundTask", 1, 0, false)]));
        s.look(&json!([]));
        s.look(&json!([]));
        assert!(s.lines().is_empty());
    }

    #[test]
    fn a_paused_queue_says_so_and_a_working_one_of_its_kind_wins() {
        let mut s = Queues::default();
        let v = json!([q("smartSearch", 0, 500, true)]);
        s.look(&v);
        s.look(&v);
        assert_eq!(s.lines(), [Line::new(Kind::SmartSearch, State::Paused)]);
        s.look(&json!([
            q("ocr", 1, 0, false),
            q("smartSearch", 0, 500, true)
        ]));
        assert_eq!(s.lines(), [Line::running(Kind::SmartSearch)]);
        // Not an answer: it did not end by that, and is not told for ever.
        s.look(&json!({"message": "Forbidden"}));
        s.look(&Value::Null);
        assert_eq!(s.lines(), [Line::running(Kind::SmartSearch)]);
        s.look(&Value::Null);
        assert!(s.lines().is_empty());
    }

    #[test]
    fn new_photos_come_from_a_phone_unless_imported() {
        let t = Instant::now();
        let s = |n| t + Duration::from_secs(n);
        let mut a = Arrivals {
            count: None,
            rose: None,
            imported: None,
        };
        // The first number is no news, also after no answer.
        for (n, c) in [(0, Some(50)), (5, None), (10, Some(0)), (15, Some(70))] {
            a.look(c, false, s(n));
            assert_eq!(a.line(s(n)), None);
        }
        a.look(Some(71), false, s(20));
        assert_eq!(a.line(s(20)), Some(Line::running(Kind::PhoneBackup)));
        assert!(a.line(s(79)).is_some() && a.line(s(80)).is_none());
        // Fewer (deleted) is not arriving.
        a.look(Some(60), false, s(100));
        assert_eq!(a.line(s(100)), None);
        a.look(Some(90), true, s(110));
        a.look(Some(95), false, s(150));
        assert_eq!(a.line(s(150)), None, "the import's own photos");
        a.look(Some(96), false, s(171));
        assert!(a.line(s(171)).is_some());
    }
}
