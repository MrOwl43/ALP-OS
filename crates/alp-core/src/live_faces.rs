// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Advanced > People in photos (ADR 0052, decision 8;
//! `docs/plans/0.3-faces-screens.md`, "Wiring"): alpd runs
//! `/usr/bin/alp-faces` for the signed-in screen and serves one face
//! picture per row.
//!
//! - Off on every box until the person turns it on: alpd never runs
//!   `alp-faces on` by itself, and starts the timer only while the face
//!   folder says "enabled" and the photo service runs.
//! - `alp-faces` gets one argument each, never a shell, a clean environment,
//!   a time limit and an output limit; its JSON is passed on only after it
//!   was read as JSON.
//! - Names, ids and answers are checked here again (the screen checked them
//!   first, `alp-faces` checks them a third time).
//! - `faces/face` only for photos named in the last `faces/review`, so the
//!   page cannot be used to read other photos (docs/security/faces.md, 12).
//! - Without the program (an image without face recognition) every call
//!   answers `faces.missing` and the state does not announce `faces`.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use alp_live::fail::Fail;
use alp_live::{immich, index};
use serde_json::{Value, json};

use crate::console::{Request, Response};
use crate::live_media::{dest_ok, file_headers, query_param};

/// The program (image/faces, `just _stage`, installed profile).
pub const BIN: &str = "/usr/bin/alp-faces";
/// One `alp-faces sync` every 15 minutes (image/faces/alp-faces-sync.timer).
pub const TIMER: &str = "alp-faces-sync.timer";
pub const SERVICE: &str = "alp-faces-sync.service";
/// The face folder in the encrypted index and the switch in it.
const DIR: &str = "/var/lib/alp-index/alp/faces";
const ENABLED: &str = "/var/lib/alp-index/alp/faces/enabled";
/// What ALP-OS made in the photo service; left behind by an `off` that
/// could not finish (the photo service did not answer).
const MAP: &str = "/var/lib/alp-index/alp/faces/immich.txt";

/// Longest name, in characters (as `alp_faces::review::MAX_NAME`).
pub const MAX_NAME: usize = 60;
/// Largest answer read from `alp-faces` (a review lists at most a few
/// hundred rows; far below this).
const OUT_MAX: usize = 1 << 20;
/// Largest error text kept from `alp-faces` (logged only as its length).
const ERR_MAX: usize = 8 << 10;
/// Largest face picture served (the screen reads at most 4 MiB).
pub const PICTURE_MAX: usize = 4 << 20;
/// Photos remembered from the last review (people, groups and questions
/// each show one face; far below this).
const REVIEW_MAX: usize = 2000;
/// `alp-faces` runs started from the screen at the same time.
const RUNS_MAX: usize = 2;

const REVIEW_SECS: u64 = 30;
/// Answers talk to the photo service (a deletion removes the person's
/// faces one by one); `alp-faces` writes its files atomically, so a run
/// stopped at the limit loses only that answer.
const ANSWER_SECS: u64 = 120;
const ON_SECS: u64 = 30;
/// Turning off removes every face ALP-OS made in the photo service.
const OFF_SECS: u64 = 2 * 3600;
/// An `off` that could not finish is tried again this often.
const OFF_RETRY: Duration = Duration::from_secs(600);

const CODE_MISSING: &str = "ALP-APP-100";
const CODE_FAILED: &str = "ALP-APP-101";

/// Is face recognition in this image?
pub fn available() -> bool {
    Faces::live().available()
}

/// The screen's calls and the face pictures they may ask for.
pub struct Faces {
    bin: PathBuf,
    /// Photo ids named in the last review: the only ones `faces/face`
    /// serves.
    review: Mutex<HashSet<String>>,
    /// `alp-faces off` runs in the background.
    off: Arc<AtomicBool>,
    runs: Arc<AtomicUsize>,
    last_off_try: Mutex<Option<Instant>>,
}

static LIVE: LazyLock<Faces> = LazyLock::new(|| Faces::new(BIN));

/// A call of the screen, checked.
#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    Review,
    On,
    Off,
    /// `alp-faces` arguments of an answer (`rename`, `name-group`,
    /// `answer`, `delete-person`).
    Answer(Vec<String>),
    Face(String),
}

impl Faces {
    pub fn new(bin: impl Into<PathBuf>) -> Self {
        Faces {
            bin: bin.into(),
            review: Mutex::new(HashSet::new()),
            off: Arc::new(AtomicBool::new(false)),
            runs: Arc::new(AtomicUsize::new(0)),
            last_off_try: Mutex::new(None),
        }
    }

    pub fn live() -> &'static Faces {
        &LIVE
    }

    pub fn available(&self) -> bool {
        self.bin.is_file()
    }

    /// Forget the photos of the last review (the console locked).
    pub fn forget_review(&self) {
        lock(&self.review).clear();
    }

    /// `faces/<route>`, after sign-in and with the index open (live_api).
    pub fn handle(&self, route: &str, req: &Request) -> Result<Response, Fail> {
        let call = parse_call(route, req)?;
        if !self.available() {
            return Err(missing());
        }
        match call {
            Call::Review => self.review(),
            Call::Face(id) => self.face(&id, req),
            Call::On => self.turn_on(),
            Call::Off => Ok(self.turn_off()),
            Call::Answer(args) => {
                if self.off.load(Ordering::SeqCst) {
                    return Err(busy());
                }
                let v = self.run(&args, ANSWER_SECS)?;
                Ok(Response::json(200, &v))
            }
        }
    }

    fn review(&self) -> Result<Response, Fail> {
        // Turning off erases everything: the page shows "off" at once.
        if self.off.load(Ordering::SeqCst) {
            self.forget_review();
            return Ok(Response::json(200, &json!({"enabled": false})));
        }
        let v = self.run(&["review".into()], REVIEW_SECS)?;
        if !v["enabled"].is_boolean() {
            eprintln!("alpd: faces: the review is not a review");
            return Err(failed());
        }
        *lock(&self.review) = review_photos(&v);
        Ok(Response::json(200, &v))
    }

    fn face(&self, id: &str, req: &Request) -> Result<Response, Fail> {
        if !dest_ok(req) {
            return Err(Fail::new(
                "request.forbidden",
                "This request is only allowed from the ALPArchive screen.",
            ));
        }
        if !lock(&self.review).contains(id) {
            return Err(not_in_review());
        }
        let (kind, body) = immich::asset_preview(id)?;
        if kind != "image/jpeg" || body.len() > PICTURE_MAX {
            eprintln!(
                "alpd: faces: a preview was refused ({kind:?}, {} bytes)",
                body.len()
            );
            return Err(Fail::new(
                "faces.picture",
                "This face picture could not be shown.",
            ));
        }
        Ok(Response {
            status: 200,
            content_type: "image/jpeg",
            headers: file_headers(body.len() as u64, None),
            body,
        })
    }

    fn turn_on(&self) -> Result<Response, Fail> {
        if self.off.load(Ordering::SeqCst) {
            return Err(busy());
        }
        // `on` prints a sentence, not JSON.
        self.run_text(&["on".into()], ON_SECS)?;
        eprintln!("alpd: faces: turned on from the screen");
        if unit_active(immich::UNIT) {
            systemctl(&["start", "--no-block", TIMER]);
        }
        Ok(Response::json(200, &json!({"enabled": true})))
    }

    /// Stops the timer and any run, then `alp-faces off` in the background.
    fn turn_off(&self) -> Response {
        self.forget_review();
        if !self.off.swap(true, Ordering::SeqCst) {
            eprintln!("alpd: faces: turning off from the screen");
            self.spawn_off();
        }
        Response::json(202, &json!({"enabled": false}))
    }

    /// `self.off` is set by the caller and cleared by the thread.
    fn spawn_off(&self) {
        *lock(&self.last_off_try) = Some(Instant::now());
        let (bin, off, runs) = (self.bin.clone(), self.off.clone(), self.runs.clone());
        std::thread::spawn(move || {
            systemctl(&["stop", TIMER]);
            // A running sync stops at once (it saves every 25 photos and
            // writes atomically; off erases the files anyway).
            systemctl(&["stop", SERVICE]);
            // Waits for a place: an answer that runs now ends first.
            let slot = loop {
                if let Some(s) = Slot::take(&runs) {
                    break s;
                }
                std::thread::sleep(Duration::from_millis(200));
            };
            match run_capped(
                &bin,
                &["off".into()],
                Duration::from_secs(OFF_SECS),
                OUT_MAX,
            ) {
                Ok(_) => eprintln!("alpd: faces: turned off, face data erased"),
                Err(e) => eprintln!(
                    "alpd: faces: {CODE_FAILED}: turning off did not finish ({e}); tried again later"
                ),
            }
            drop(slot);
            off.store(false, Ordering::SeqCst);
        });
    }

    /// Background, every 30 s: the timer runs while face recognition is on
    /// and the photo service runs (it stops with the photo service,
    /// `PartOf=`); an `off` that could not finish is tried again.
    pub fn tick(&self) {
        if !self.available() || !index::is_open() || self.off.load(Ordering::SeqCst) {
            return;
        }
        let step = next_step(
            Path::new(ENABLED).exists(),
            Path::new(MAP).exists() && Path::new(DIR).is_dir(),
            || unit_active(immich::UNIT),
            || unit_active(TIMER),
            lock(&self.last_off_try).is_none_or(|t| t.elapsed() >= OFF_RETRY),
        );
        match step {
            Step::Nothing => {}
            Step::StartTimer => {
                eprintln!("alpd: faces: starting the timer");
                systemctl(&["start", "--no-block", TIMER]);
            }
            Step::FinishOff => {
                if !self.off.swap(true, Ordering::SeqCst) {
                    eprintln!("alpd: faces: finishing an earlier turn-off");
                    self.spawn_off();
                }
            }
        }
    }

    /// Runs `alp-faces` and reads its answer as one JSON object.
    fn run(&self, args: &[String], secs: u64) -> Result<Value, Fail> {
        let out = self.run_bytes(args, secs)?;
        serde_json::from_slice::<Value>(&out)
            .ok()
            .filter(Value::is_object)
            .ok_or_else(|| {
                eprintln!("alpd: faces: {} did not answer JSON", args[0]);
                failed()
            })
    }

    fn run_text(&self, args: &[String], secs: u64) -> Result<(), Fail> {
        self.run_bytes(args, secs).map(|_| ())
    }

    fn run_bytes(&self, args: &[String], secs: u64) -> Result<Vec<u8>, Fail> {
        let _slot = Slot::take(&self.runs).ok_or_else(busy)?;
        let what = args.first().map_or("", String::as_str);
        run_capped(&self.bin, args, Duration::from_secs(secs), OUT_MAX).map_err(|e| {
            // Never the error text itself: it could hold what was typed.
            eprintln!("alpd: faces: {CODE_FAILED}: alp-faces {what}: {e}");
            failed()
        })
    }

    /// Tests: wait for a background `off`.
    #[cfg(test)]
    fn wait_off(&self) {
        let t = Instant::now();
        while self.off.load(Ordering::SeqCst) && t.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// What the background tick does next.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Nothing,
    StartTimer,
    FinishOff,
}

/// The tick's rule, without systemd: only `enabled` (the person turned it
/// on) ever starts the timer, and only while the photo service runs.
pub fn next_step(
    enabled: bool,
    leftovers: bool,
    photos_running: impl FnOnce() -> bool,
    timer_running: impl FnOnce() -> bool,
    may_retry_off: bool,
) -> Step {
    if enabled {
        if photos_running() && !timer_running() {
            return Step::StartTimer;
        }
        return Step::Nothing;
    }
    if leftovers && may_retry_off && photos_running() {
        return Step::FinishOff;
    }
    Step::Nothing
}

/// One of [`RUNS_MAX`] places for a run; given back when dropped.
struct Slot<'a>(&'a AtomicUsize);

impl<'a> Slot<'a> {
    fn take(n: &'a AtomicUsize) -> Option<Self> {
        n.try_update(Ordering::SeqCst, Ordering::SeqCst, |v| {
            (v < RUNS_MAX).then_some(v + 1)
        })
        .ok()
        .map(|_| Slot(n))
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Checks a call of the screen: the route, the method and every field.
pub fn parse_call(route: &str, req: &Request) -> Result<Call, Fail> {
    let get = req.method == "GET";
    let post = req.method == "POST";
    let wrong = || Fail::new("request.not_found", "Not found.");
    let body = || {
        serde_json::from_slice::<Value>(&req.body)
            .ok()
            .filter(Value::is_object)
            .ok_or_else(|| Fail::new("request.json", "The request is not valid JSON."))
    };
    let s = |x: &str| x.to_string();
    Ok(match route {
        "review" if get => Call::Review,
        "face" if get => {
            let id = query_param(&req.query, "asset").ok_or_else(not_in_review)?;
            if !is_uuid(&id) {
                return Err(not_in_review());
            }
            Call::Face(id.to_ascii_lowercase())
        }
        "on" if post => body().map(|_| Call::On)?,
        "off" if post => body().map(|_| Call::Off)?,
        "answer" if post => {
            let b = body()?;
            let key = number(&b, "key")?;
            let word = b["answer"]
                .as_str()
                .filter(|w| ["yes", "no", "not-a-face"].contains(w))
                .ok_or_else(|| bad("\"answer\" must be yes, no or not-a-face."))?;
            Call::Answer(vec![s("answer"), key.to_string(), s(word)])
        }
        "name-group" if post => {
            let b = body()?;
            let group = b["group"]
                .as_str()
                .filter(|g| is_uuid(g))
                .ok_or_else(|| bad("\"group\" must be a group id."))?;
            Call::Answer(vec![s("name-group"), group.to_ascii_lowercase(), name(&b)?])
        }
        "rename" if post => {
            let b = body()?;
            let person = number(&b, "person")?;
            Call::Answer(vec![s("rename"), person.to_string(), name(&b)?])
        }
        "delete-person" if post => {
            let b = body()?;
            let person = number(&b, "person")?;
            let forget = match &b["forget_faces"] {
                Value::Null => false,
                v => v
                    .as_bool()
                    .ok_or_else(|| bad("\"forget_faces\" must be true or false."))?,
            };
            let mut a = vec![s("delete-person"), person.to_string()];
            if forget {
                a.push(s("--forget-faces"));
            }
            Call::Answer(a)
        }
        "review" | "face" | "on" | "off" | "answer" | "name-group" | "rename" | "delete-person" => {
            return Err(Fail::new("request.method", "Method not allowed."));
        }
        _ => return Err(wrong()),
    })
}

fn number(b: &Value, k: &str) -> Result<u64, Fail> {
    b[k].as_u64()
        .ok_or_else(|| Fail::new("request.json", format!("\"{k}\" must be a number.")))
}

/// A typed name: 1 to [`MAX_NAME`] characters after trimming and folding
/// inner spaces, no control characters and no direction marks (a name
/// could turn a sentence around).
pub fn clean_name(s: &str) -> Option<String> {
    // Checked before spaces are folded: the screen never sends a tab or a
    // line break (it folds them itself).
    if s.chars().any(char::is_control) {
        return None;
    }
    let name = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let direction = |c: char| matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    (!name.is_empty()
        && name.chars().count() <= MAX_NAME
        && !name.chars().any(|c| c.is_control() || direction(c)))
    .then_some(name)
}

fn name(b: &Value) -> Result<String, Fail> {
    b["name"]
        .as_str()
        .and_then(clean_name)
        .ok_or_else(|| bad("The name must be 1 to 60 letters, without special characters."))
}

/// A photo service id: 8-4-4-4-12 hex digits.
pub fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// Every photo a review shows a face of (people, groups, questions).
pub fn review_photos(v: &Value) -> HashSet<String> {
    let mut set = HashSet::new();
    for list in ["people", "groups", "questions"] {
        for row in v[list].as_array().into_iter().flatten() {
            if let Some(id) = row["face"]["asset"].as_str().filter(|s| is_uuid(s))
                && set.len() < REVIEW_MAX
            {
                set.insert(id.to_ascii_lowercase());
            }
        }
    }
    set
}

/// Runs `bin` with `args` (one argument each, no shell, an empty
/// environment but `PATH`), at most `limit`; its standard output, at most
/// `max` bytes. Anything longer, a late end or a failure is an error (the
/// reason, never the program's own words).
pub fn run_capped(
    bin: &Path,
    args: &[String],
    limit: Duration,
    max: usize,
) -> Result<Vec<u8>, String> {
    let mut child = Command::new(bin)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("not started ({})", e.kind()))?;
    let out = capped(child.stdout.take(), max);
    let err = capped(child.stderr.take(), ERR_MAX);
    let t = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if t.elapsed() < limit => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("stopped after {} s", limit.as_secs()));
            }
        }
    };
    let (out, too_long) = out.join().unwrap_or_default();
    let (err, _) = err.join().unwrap_or_default();
    if !status.success() {
        return Err(format!("{status} ({} bytes of errors)", err.len()));
    }
    if too_long {
        return Err(format!("answer longer than {max} bytes"));
    }
    Ok(out)
}

/// Reads at most `max` bytes, then drains the rest (so the program never
/// waits on a full pipe); true when there was more.
fn capped(
    pipe: Option<impl Read + Send + 'static>,
    max: usize,
) -> std::thread::JoinHandle<(Vec<u8>, bool)> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let Some(p) = pipe else {
            return (buf, false);
        };
        let mut p = p;
        let _ = (&mut p).take(max as u64).read_to_end(&mut buf);
        let more = std::io::copy(&mut p, &mut std::io::sink()).unwrap_or(0) > 0;
        (buf, more)
    })
}

fn unit_active(unit: &str) -> bool {
    // Never the test machine's own systemd.
    if cfg!(test) {
        return false;
    }
    Command::new("systemctl")
        .args(["is-active", "--quiet", unit])
        .status()
        .is_ok_and(|s| s.success())
}

fn systemctl(args: &[&str]) {
    if cfg!(test) {
        return;
    }
    let _ = Command::new("systemctl").args(args).status();
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn bad(msg: &str) -> Fail {
    Fail::new("request.json", msg)
}

pub fn missing() -> Fail {
    Fail::new(
        "faces.missing",
        "People in photos is not part of this version of ALP-OS.",
    )
    .with_code(CODE_MISSING)
}

fn failed() -> Fail {
    Fail::new(
        "faces.failed",
        "People in photos did not answer. Please try again in a moment.",
    )
    .with_code(CODE_FAILED)
}

fn busy() -> Fail {
    Fail::new(
        "faces.busy",
        "People in photos is busy. Please try again in a moment.",
    )
}

fn not_in_review() -> Fail {
    Fail::new(
        "faces.not_in_review",
        "This face picture is not on the page.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn req(method: &str, query: &str, body: &str) -> Request {
        Request {
            method: method.into(),
            query: query.into(),
            body: body.as_bytes().to_vec(),
            ..Request::default()
        }
    }

    fn post(route: &str, body: &str) -> Result<Call, Fail> {
        parse_call(route, &req("POST", "", body))
    }

    fn args(v: &[&str]) -> Call {
        Call::Answer(v.iter().map(|s| s.to_string()).collect())
    }

    const G: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";

    /// A stand-in `alp-faces`: a shell script that writes what it was asked
    /// to `calls` and answers like the real program.
    fn fake(name: &str, script: &str) -> (Faces, PathBuf) {
        let d = std::env::temp_dir().join(format!("alpd-faces-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let bin = d.join("alp-faces");
        let calls = d.join("calls");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\nprintf '%s|' \"$@\" >>{}\necho >>{}\n{script}\n",
                calls.display(),
                calls.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        (Faces::new(&bin), calls)
    }

    #[test]
    fn answers_are_checked_and_become_one_argument_each() {
        assert_eq!(
            post("answer", r#"{"key": 7, "answer": "not-a-face"}"#).unwrap(),
            args(&["answer", "7", "not-a-face"])
        );
        for bad in [
            r#"{"key": 7, "answer": "maybe"}"#,
            r#"{"key": 7, "answer": "yes; rm -rf /"}"#,
            r#"{"key": -1, "answer": "yes"}"#,
            r#"{"key": "7", "answer": "yes"}"#,
            r#"{"key": 1.5, "answer": "yes"}"#,
            r#"{"answer": "yes"}"#,
            r#"[]"#,
            "not json",
        ] {
            assert_eq!(
                post("answer", bad).unwrap_err().key,
                "request.json",
                "{bad}"
            );
        }
        assert_eq!(
            post(
                "name-group",
                &format!(
                    r#"{{"group": "{}", "name": "  Dana   Levi "}}"#,
                    G.to_uppercase()
                )
            )
            .unwrap(),
            args(&["name-group", G, "Dana Levi"])
        );
        for g in [
            "../x",
            "0f1e2d3c4b5a69788796a5b4c3d2e1f0",
            "",
            "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1fg",
        ] {
            let b = json!({"group": g, "name": "Dana"}).to_string();
            assert_eq!(
                post("name-group", &b).unwrap_err().key,
                "request.json",
                "{g}"
            );
        }
        assert_eq!(
            post("rename", r#"{"person": 3, "name": "דנה"}"#).unwrap(),
            args(&["rename", "3", "דנה"])
        );
        // A name that starts with a dash stays one argument (alp-faces
        // reads its options only from known words).
        assert_eq!(
            post("rename", r#"{"person": 3, "name": "--forget-faces"}"#).unwrap(),
            args(&["rename", "3", "--forget-faces"])
        );
        assert_eq!(
            post("delete-person", r#"{"person": 3, "forget_faces": true}"#).unwrap(),
            args(&["delete-person", "3", "--forget-faces"])
        );
        assert_eq!(
            post("delete-person", r#"{"person": 3}"#).unwrap(),
            args(&["delete-person", "3"])
        );
        assert_eq!(
            post("delete-person", r#"{"person": 3, "forget_faces": "yes"}"#)
                .unwrap_err()
                .key,
            "request.json"
        );
        assert_eq!(post("on", "{}").unwrap(), Call::On);
        assert_eq!(post("off", "{}").unwrap(), Call::Off);
        assert_eq!(post("on", "").unwrap_err().key, "request.json");
        assert_eq!(
            parse_call("review", &req("POST", "", "{}"))
                .unwrap_err()
                .key,
            "request.method"
        );
        assert_eq!(
            parse_call("on", &req("GET", "", "")).unwrap_err().key,
            "request.method"
        );
        assert_eq!(post("sync", "{}").unwrap_err().key, "request.not_found");
        assert_eq!(post("scan", "{}").unwrap_err().key, "request.not_found");
    }

    #[test]
    fn names_are_checked_again() {
        assert_eq!(clean_name(" Dana "), Some("Dana".into()));
        assert_eq!(clean_name(&"a".repeat(60)), Some("a".repeat(60)));
        assert_eq!(clean_name(&"א".repeat(60)), Some("א".repeat(60)));
        for bad in [
            "",
            "   ",
            "Dana\u{0}",
            "Da\nna",
            "Dana\u{7f}",
            "\u{202E}anaD",
            "Dana\u{2066}",
        ] {
            assert_eq!(clean_name(bad), None, "{bad:?}");
        }
        assert_eq!(clean_name(&"a".repeat(61)), None);
        let b = json!({"person": 1, "name": "a".repeat(61)}).to_string();
        assert_eq!(post("rename", &b).unwrap_err().key, "request.json");
    }

    #[test]
    fn face_pictures_only_for_photos_of_the_last_review() {
        let face = |q: &str| parse_call("face", &req("GET", q, ""));
        assert_eq!(face(&format!("asset={G}")).unwrap(), Call::Face(G.into()));
        for q in ["", "asset=", "asset=..%2Fx", "asset=1", "other=1"] {
            assert_eq!(face(q).unwrap_err().key, "faces.not_in_review", "{q}");
        }
        let other = "11111111-2222-3333-4444-555555555555";
        let (f, _) = fake(
            "review",
            &format!(
                r#"echo '{{"enabled": true, "people": [{{"id": 1, "name": "D", "face": {{"asset": "{}", "x": 0, "y": 0, "w": 1, "h": 1}}}}], "groups": [{{"id": "{G}", "faces": 2, "face": {{"asset": "../etc"}}}}], "questions": []}}'"#,
                G.to_uppercase()
            ),
        );
        let ask = |id: &str| f.handle("face", &req("GET", &format!("asset={id}"), ""));
        // Before any review: nothing.
        assert_eq!(ask(G).unwrap_err().key, "faces.not_in_review");
        let r = f.handle("review", &req("GET", "", "")).unwrap();
        assert_eq!(r.status, 200);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["people"][0]["id"], 1);
        assert_eq!(*lock(&f.review), HashSet::from([G.to_string()]));
        // A photo the review did not name is refused before the photo
        // service is asked.
        assert_eq!(ask(other).unwrap_err().key, "faces.not_in_review");
        // A browser page may not open it as a page of its own.
        let mut page = req("GET", &format!("asset={G}"), "");
        page.headers = vec![("sec-fetch-dest".into(), "document".into())];
        assert_eq!(
            f.handle("face", &page).unwrap_err().key,
            "request.forbidden"
        );
        // Locking the console forgets the review.
        f.forget_review();
        assert_eq!(ask(G).unwrap_err().key, "faces.not_in_review");
    }

    #[test]
    fn without_the_program_every_call_says_not_in_this_version() {
        let f = Faces::new("/nonexistent/alp-faces");
        assert!(!f.available());
        for (m, route, body) in [
            ("GET", "review", ""),
            ("POST", "on", "{}"),
            ("POST", "off", "{}"),
            ("POST", "rename", r#"{"person": 1, "name": "Dana"}"#),
        ] {
            let e = f.handle(route, &req(m, "", body)).unwrap_err();
            assert_eq!(
                (e.key, e.code),
                ("faces.missing", Some(CODE_MISSING)),
                "{route}"
            );
        }
        assert!(!f.off.load(Ordering::SeqCst));
    }

    #[test]
    fn the_program_gets_one_argument_each_and_its_json_is_read() {
        let (f, calls) = fake("args", r#"echo '{"done": true}'"#);
        let r = f
            .handle(
                "rename",
                &req(
                    "POST",
                    "",
                    r#"{"person": 4, "name": "Dana $(id) 'x' Levi"}"#,
                ),
            )
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&r.body).unwrap(),
            json!({"done": true})
        );
        let got = std::fs::read_to_string(&calls).unwrap();
        assert_eq!(got.trim(), "rename|4|Dana $(id) 'x' Levi|");
        // Not JSON, too long, failing or slow: an error, never passed on.
        for (name, script) in [
            ("notjson", "echo 'face recognition is on'"),
            ("array", "echo '[1]'"),
            (
                "fails",
                "echo '{\"done\": true}'; echo 'secret name' >&2; exit 1",
            ),
        ] {
            let (f, _) = fake(name, script);
            let e = f
                .handle("answer", &req("POST", "", r#"{"key": 1, "answer": "yes"}"#))
                .unwrap_err();
            assert_eq!(
                (e.key, e.code),
                ("faces.failed", Some(CODE_FAILED)),
                "{name}"
            );
            assert!(!e.message.contains("secret"));
        }
        // An answer longer than the limit is refused (the rest is drained,
        // so the program is not left waiting).
        let (long, _) = fake(
            "long",
            "head -c 2000000 /dev/zero | tr '\\0' ' '; echo '{}'",
        );
        assert!(long.run(&["review".into()], 10).is_err());
        let e = run_capped(&long.bin, &["x".into()], Duration::from_secs(10), 1000).unwrap_err();
        assert!(e.starts_with("answer longer"), "{e}");
        // A slow one is stopped at the limit.
        let started = Instant::now();
        let (slow, _) = fake("slow", "sleep 5; echo '{}'");
        let e = run_capped(&slow.bin, &["x".into()], Duration::from_millis(300), 10).unwrap_err();
        assert!(e.starts_with("stopped after"), "{e}");
        assert!(started.elapsed() < Duration::from_secs(4));
        // The environment is empty but PATH: no credentials and no other
        // face folder reach it from alpd's own environment.
        let (f, _) = fake("env", "env >\"$0.env\"; echo '{\"enabled\": false}'");
        f.handle("review", &req("GET", "", "")).unwrap();
        let env = std::fs::read_to_string(f.bin.with_extension("env")).unwrap();
        let names: Vec<&str> = env.lines().filter_map(|l| l.split('=').next()).collect();
        assert!(
            names
                .iter()
                .all(|n| ["PATH", "PWD", "SHLVL", "_", "OLDPWD"].contains(n)),
            "{env}"
        );
        assert!(env.contains("PATH=/usr/sbin:/usr/bin"));
    }

    #[test]
    fn turning_off_answers_at_once_and_runs_in_the_background() {
        let (f, calls) = fake("off", "sleep 1; echo 'face recognition is off'");
        let r = f.handle("off", &req("POST", "", "{}")).unwrap();
        assert_eq!(r.status, 202);
        assert_eq!(
            serde_json::from_slice::<Value>(&r.body).unwrap(),
            json!({"enabled": false})
        );
        // While it runs: the page reads "off", answers and on wait.
        let r = f.handle("review", &req("GET", "", "")).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&r.body).unwrap(),
            json!({"enabled": false})
        );
        assert_eq!(
            f.handle("on", &req("POST", "", "{}")).unwrap_err().key,
            "faces.busy"
        );
        assert_eq!(
            f.handle("answer", &req("POST", "", r#"{"key": 1, "answer": "yes"}"#))
                .unwrap_err()
                .key,
            "faces.busy"
        );
        f.wait_off();
        assert!(!f.off.load(Ordering::SeqCst));
        assert_eq!(std::fs::read_to_string(&calls).unwrap().trim(), "off|");
    }

    #[test]
    fn only_the_person_turns_it_on_and_the_timer_follows_the_switch() {
        // Off (no "enabled"): the timer never starts, whatever runs.
        assert_eq!(
            next_step(false, false, || true, || false, true),
            Step::Nothing
        );
        // On, the photo service runs, the timer does not: start it.
        assert_eq!(
            next_step(true, false, || true, || false, true),
            Step::StartTimer
        );
        assert_eq!(
            next_step(true, false, || true, || true, true),
            Step::Nothing
        );
        // No photo service: no timer (it needs the gallery).
        assert_eq!(
            next_step(true, false, || false, || false, true),
            Step::Nothing
        );
        // An earlier off left faces in the photo service: finish it, not
        // too often, and only with the photo service.
        assert_eq!(
            next_step(false, true, || true, || false, true),
            Step::FinishOff
        );
        assert_eq!(
            next_step(false, true, || true, || false, false),
            Step::Nothing
        );
        assert_eq!(
            next_step(false, true, || false, || false, true),
            Step::Nothing
        );
        // The tick never runs `alp-faces on`: only the screen's call does.
        let src = include_str!("live_faces.rs");
        let on_calls = src.matches(concat!("[\"on", "\".into()]")).count();
        assert_eq!(on_calls, 1, "alp-faces on is run from exactly one place");
    }

    #[test]
    fn the_units_are_off_by_default() {
        let timer = include_str!("../../../image/faces/alp-faces-sync.timer");
        let service = include_str!("../../../image/faces/alp-faces-sync.service");
        // No [Install]: no preset or `systemctl enable` can start it at
        // boot; alpd starts it (`tick`).
        let section = |u: &str| u.lines().any(|l| l.trim() == "[Install]");
        assert!(!section(timer) && !section(service));
        assert!(service.contains("ConditionPathExists=/var/lib/alp-index/alp/faces/enabled"));
        assert!(service.contains(&format!("ExecStart={BIN} sync")));
        assert!(timer.contains("PartOf=alp-immich.service"));
        assert_eq!(ENABLED, format!("{DIR}/enabled"));
    }

    #[test]
    fn review_photos_keeps_only_ids() {
        let v = json!({"people": [{"face": {"asset": G}}, {"face": null}],
                       "groups": [{"face": {"asset": "x"}}],
                       "questions": [{"face": {"asset": G.to_uppercase()}}]});
        assert_eq!(review_photos(&v), HashSet::from([G.to_string()]));
        assert!(review_photos(&json!({"enabled": false})).is_empty());
    }
}
