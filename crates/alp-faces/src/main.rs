// SPDX-License-Identifier: AGPL-3.0-or-later
//! `alp-faces`: run the face models from the command line (ADR 0052).
//!
//! ```text
//! alp-faces check-models [--models DIR]
//! alp-faces scan [--models DIR] [--runtime LIB] [--threads N] PHOTO.jpg...
//! alp-faces eval [--models DIR] [--runtime LIB] [--threads N] [--confirm N] FOLDER
//! alp-faces on | off | status
//! alp-faces sync [--models DIR] [--runtime LIB] [--threads N] [--minutes N] [--limit N]
//! alp-faces delete-person ID [--forget-faces]
//! alp-faces review
//! alp-faces rename ID NAME
//! alp-faces name-group GROUP NAME
//! alp-faces answer FACE yes|no|not-a-face [PERSON]
//! ```
//!
//! `review` prints what the box's screen shows (people, suggested groups,
//! questions) as JSON; `rename`, `name-group`, `answer` and `delete-person`
//! are the family's answers from that screen (`alp_faces::review`). They
//! never wait for a running `sync`: while it holds the face files, an answer
//! goes to the inbox (`{"queued": true}`) and that run takes it in before it
//! saves. Every answer marks the next `sync` to decide again.
//!
//! `on`, `off`, `status`, `sync` and `delete-person` work on the face files
//! in the encrypted index (`/var/lib/alp-index/alp/faces`) and the family
//! account's People in the photo service. Face recognition is off until
//! `on`; `sync` then does nothing but exit. `off` removes every person and
//! face ALP-OS made in the photo service and erases the face files.
//!
//! `eval` reads `FOLDER/<person>/*.jpg` (one folder per person) and prints
//! the accuracy report of `alp_faces::eval`. The runtime library defaults to
//! `ORT_DYLIB_PATH`, else Debian's `libonnxruntime.so.1.21`.

use alp_faces::detect::{self, QualityLimits};
use alp_faces::eval::{self, Labelled};
use alp_faces::family::{Face, Settings};
use alp_faces::model::{self, AURAFACE, FaceDetector, MODEL_DIR, YUNET};
use alp_faces::{image, immich, onnx, photos, review, store};
use serde_json::json;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

struct Args {
    models: PathBuf,
    runtime: String,
    threads: usize,
    confirm: usize,
    limit: usize,
    minutes: u64,
    forget_faces: bool,
    rest: Vec<String>,
}

fn parse(cmd: &str, mut it: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut a = Args {
        models: PathBuf::from(MODEL_DIR),
        runtime: std::env::var("ORT_DYLIB_PATH")
            .unwrap_or_else(|_| onnx::DEFAULT_RUNTIME.to_owned()),
        threads: 2,
        confirm: 3,
        limit: 1_000_000,
        minutes: 30,
        forget_faces: false,
        rest: Vec::new(),
    };
    if matches!(cmd, "rename" | "name-group") {
        // A name may look like an option.
        a.rest = it.collect();
        return Ok(a);
    }
    while let Some(x) = it.next() {
        let mut val = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        match x.as_str() {
            "--models" => a.models = PathBuf::from(val("--models")?),
            "--runtime" => a.runtime = val("--runtime")?,
            "--threads" => a.threads = val("--threads")?.parse().map_err(|_| "bad --threads")?,
            "--confirm" => a.confirm = val("--confirm")?.parse().map_err(|_| "bad --confirm")?,
            "--limit" => a.limit = val("--limit")?.parse().map_err(|_| "bad --limit")?,
            "--minutes" => a.minutes = val("--minutes")?.parse().map_err(|_| "bad --minutes")?,
            "--forget-faces" => a.forget_faces = true,
            _ if x.starts_with("--") => return Err(format!("unknown option {x}")),
            _ => a.rest.push(x),
        }
    }
    // Nothing that is done at once (`off`) is done for a call it would not
    // understand.
    if matches!(
        cmd,
        "check-models" | "on" | "off" | "status" | "sync" | "review"
    ) && let Some(x) = a.rest.first()
    {
        return Err(format!("{cmd} takes no {x}"));
    }
    Ok(a)
}

const USAGE: &str =
    "usage: alp-faces check-models|scan|eval|on|off|status|sync|delete-person [options] ...";

fn main() -> ExitCode {
    alp_live::hide::quiet_panics();
    let mut argv = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned());
    let cmd = argv.next().unwrap_or_default();
    let args = match parse(&cmd, argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let result = match cmd.as_str() {
        "check-models" => check_models(&args),
        "scan" => scan(&args),
        "eval" => run_eval(&args),
        "on" => turn_on(),
        "off" => turn_off(),
        "status" => status(),
        "sync" => sync(&args),
        "review" => show_review(),
        "rename" | "name-group" | "answer" | "delete-person" | "merge" => {
            screen_answer(&cmd, &args)
        }
        _ => Err(USAGE.to_owned()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("alp-faces: {e}");
            ExitCode::FAILURE
        }
    }
}

fn check_models(a: &Args) -> Result<(), String> {
    for m in [YUNET, AURAFACE] {
        onnx::read_checked(&a.models.join(m.file), &m).map_err(|e| e.to_string())?;
        println!("ok: {} ({}, {})", m.file, m.name, m.licence);
    }
    Ok(())
}

struct Models {
    det: onnx::Yunet,
    emb: onnx::AuraFace,
}

fn start_runtime(a: &Args) -> Result<(), String> {
    onnx::init(&a.runtime).map_err(|e| format!("{e} (runtime {})", a.runtime))
}

fn load(a: &Args) -> Result<Models, String> {
    start_runtime(a)?;
    Ok(Models {
        det: onnx::Yunet::load(&a.models, a.threads).map_err(|e| e.to_string())?,
        emb: onnx::AuraFace::load(&a.models, a.threads).map_err(|e| e.to_string())?,
    })
}

/// The largest photo `scan` and `eval` read.
const PHOTO_MOST: u64 = 256 << 20;

/// The photo and every face found in it.
fn find(
    det: &mut onnx::Yunet,
    path: &Path,
) -> Result<(model::RgbImage, Vec<detect::Detection>), String> {
    let bad = |e: String| format!("{}: {e}", path.display());
    let bytes = image::read_up_to(path, PHOTO_MOST)?;
    let img = image::decode_jpeg(&bytes).map_err(bad)?;
    let found = det.detect(&img).map_err(|e| bad(e.to_string()))?;
    Ok((img, found))
}

/// What is in a folder, in order. One that cannot be read is an error: a
/// report over a part of the photos would look complete.
fn entries(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let bad = |e: std::io::Error| format!("{}: {e}", dir.display());
    let mut all = fs::read_dir(dir)
        .map_err(bad)?
        .map(|e| e.map(|e| e.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(bad)?;
    all.sort();
    Ok(all)
}

fn scan(a: &Args) -> Result<(), String> {
    if a.rest.is_empty() {
        return Err("scan needs at least one JPEG".into());
    }
    // Only the boxes: the large model is not needed.
    start_runtime(a)?;
    let mut det = onnx::Yunet::load(&a.models, a.threads).map_err(|e| e.to_string())?;
    for p in &a.rest {
        let (_, found) = find(&mut det, Path::new(p))?;
        let faces: Vec<_> = found
            .iter()
            .map(|d| {
                let q = detect::Quality::of(d);
                let good = q.is_good(&QualityLimits::default());
                json!({"box": [d.x, d.y, d.w, d.h], "score": d.score, "good": good, "turn": q.turn})
            })
            .collect();
        println!("{}", json!({"file": p, "faces": faces}));
    }
    Ok(())
}

fn run_eval(a: &Args) -> Result<(), String> {
    let [dir] = a.rest.as_slice() else {
        return Err("eval needs one folder with a subfolder per person".into());
    };
    let mut people = Vec::new();
    for p in entries(Path::new(dir))? {
        let m = fs::metadata(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        if m.is_dir() {
            people.push(p);
        }
    }
    let mut m = load(a)?;
    let mut faces = Vec::new();
    let (mut photos, mut skipped) = (0u64, 0u64);
    for person in &people {
        let label = person
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let files = entries(person)?.into_iter().filter(|p| {
            p.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("jpg") || x.eq_ignore_ascii_case("jpeg"))
        });
        for f in files {
            photos += 1;
            // A labelled photo may show other people too: keep only photos
            // with exactly one face found, usable or not, so every label is
            // right.
            let one = find(&mut m.det, &f).and_then(|(img, found)| match found[..] {
                [d] => model::describe(&mut m.emb, &img, d, &QualityLimits::default())
                    .map_err(|e| format!("{}: {e}", f.display())),
                _ => Ok(None),
            });
            let one = match one {
                Ok(o) => o,
                Err(e) => {
                    eprintln!("skipped: {e}");
                    skipped += 1;
                    continue;
                }
            };
            let Some(o) = one else {
                skipped += 1;
                continue;
            };
            let id = faces.len() as u64;
            faces.push(Labelled {
                label: label.clone(),
                face: Face {
                    id,
                    photo: photos,
                    taken_at: None,
                    good: o.good,
                    embedding: alp_faces::family::quantise(&o.embedding),
                },
            });
        }
    }
    println!(
        "photos {photos}  used {}  skipped (no face, several faces or unreadable) {skipped}",
        faces.len()
    );
    print!(
        "{}",
        eval::evaluate(&faces, a.confirm, &Settings::default())
    );
    Ok(())
}

/// The face files in the encrypted index.
const DEFAULT_DIR: &str = "/var/lib/alp-index/alp/faces";

/// The face folder: `ALP_FACES_DIR` (the timer's unit binds the folder to a
/// path the service user can reach), else its place in the index.
fn dir() -> PathBuf {
    std::env::var_os("ALP_FACES_DIR").map_or_else(|| PathBuf::from(DEFAULT_DIR), PathBuf::from)
}

fn at(name: &str) -> PathBuf {
    dir().join(name)
}

/// One `alp-faces` at a time changes the face files (the timer's `sync`
/// and a deletion asked for on the screen).
fn lock() -> Result<File, String> {
    let path = at(".lock");
    let f = File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    f.lock().map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(f)
}

fn enabled() -> bool {
    at("enabled").exists()
}

/// The family account's key: from systemd's credential (the timer's unit)
/// or, when run by hand as root, from the index.
fn api() -> Result<immich::Http, String> {
    if let Ok(dir) = std::env::var("CREDENTIALS_DIRECTORY") {
        let k = fs::read_to_string(Path::new(&dir).join("family-key"))
            .map_err(|e| format!("family key: {e}"))?;
        let k = k.trim();
        if k.is_empty()
            || k.len() > 128
            || !k
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_+/=".contains(&b))
        {
            return Err("family key: not a key".into());
        }
        return Ok(immich::Http::new(k));
    }
    let key = alp_live::immich::family_key()
        .ok_or("the family account of the photo service does not exist yet")?;
    Ok(immich::Http::new(&key))
}

struct State {
    k: alp_faces::family::Knowledge,
    p: photos::Photos,
    m: immich::Map,
}

fn load_map() -> Result<immich::Map, String> {
    match fs::read_to_string(at("immich.txt")) {
        Ok(t) => immich::Map::decode(&t).map_err(|e| format!("immich.txt: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(immich::Map::default()),
        Err(e) => Err(format!("immich.txt: {e}")),
    }
}

fn load_state() -> Result<State, String> {
    let mut s = State {
        k: store::load(&at("knowledge.txt")).map_err(|e| e.to_string())?,
        p: photos::load(&at("photos.log")).map_err(|e| e.to_string())?,
        m: load_map()?,
    };
    immich::reserve_face_ids(&mut s.p, &s.k, &s.m);
    Ok(s)
}

/// Finishes an `off` that could not reach the photo service.
fn finish_off(m: &mut immich::Map, api: Option<&mut immich::Http>) -> Result<(), String> {
    let r = immich::finish_off(api.map(|a| a as &mut dyn immich::Api), m, &dir());
    if let Err(e) = r {
        // What is still left, so the next run goes on from there.
        save_map(m)?;
        return Err(e.to_string());
    }
    Ok(())
}

fn save_map(m: &immich::Map) -> Result<(), String> {
    save_text("immich.txt", &m.encode())
}

/// Writes a small file of the face folder whole: a new temporary file,
/// flushed, then renamed over the old one.
fn save_text(name: &str, text: &str) -> Result<(), String> {
    let tmp = at(&format!(".{name}.tmp"));
    let _ = fs::remove_file(&tmp);
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| format!("{}: {e}", tmp.display()))?;
        f.write_all(text.as_bytes())
            .and_then(|()| f.sync_all())
            .map_err(|e| format!("{}: {e}", tmp.display()))?;
    }
    fs::rename(&tmp, at(name))
        .and_then(|()| File::open(dir())?.sync_all())
        .map_err(|e| format!("{name}: {e}"))?;
    // Written as root, the timer's user could not read it (audit K014-05).
    give_to_folder_owner()
}

fn load_questions() -> Result<Vec<alp_faces::family::Question>, String> {
    match fs::read_to_string(at("questions.txt")) {
        Ok(t) => review::decode_questions(&t).map_err(|e| format!("questions.txt: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("questions.txt: {e}")),
    }
}

/// Marks that the family answered on the screen: the next sync decides again.
fn mark_answered() -> Result<(), String> {
    File::create(at("answered")).map_err(|e| format!("answered: {e}"))?;
    give_to_folder_owner()
}

/// How often the map is written while a run writes to the photo service.
const MAP_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// Saves a run's progress into the face folder.
struct Progress {
    map_at: std::time::Instant,
}

fn told<E: std::fmt::Display>(r: Result<(), E>) {
    if let Err(e) = r {
        eprintln!("alp-faces: progress not saved: {e}");
    }
}

impl immich::Keep for Progress {
    fn photos(&mut self, p: &mut photos::Photos) {
        told(photos::flush(&at("photos.log"), p));
    }

    fn all(
        &mut self,
        k: &alp_faces::family::Knowledge,
        p: &mut photos::Photos,
        m: &immich::Map,
    ) -> bool {
        let knowledge = store::save(&at("knowledge.txt"), k);
        let faces = photos::flush(&at("photos.log"), p);
        let saved = knowledge.is_ok() && faces.is_ok();
        told(knowledge);
        told(faces);
        self.map(m, true);
        saved
    }

    fn map(&mut self, m: &immich::Map, now: bool) {
        if now || self.map_at.elapsed() >= MAP_EVERY {
            told(save_map(m));
            self.map_at = std::time::Instant::now();
        }
    }

    /// `off` takes the mark away first, then waits for this run.
    fn stop(&self) -> bool {
        !enabled()
    }
}

fn save_state(s: &mut State) -> Result<(), String> {
    store::save(&at("knowledge.txt"), &s.k).map_err(|e| e.to_string())?;
    photos::flush(&at("photos.log"), &mut s.p).map_err(|e| e.to_string())?;
    save_map(&s.m)?;
    give_to_folder_owner()
}

fn turn_on() -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir())
        .map_err(|e| format!("{}: {e}", dir().display()))?;
    // The folder belongs to the service user the timer runs as.
    if let Some((uid, gid)) = user_ids("alp-faces") {
        std::os::unix::fs::chown(dir(), Some(uid), Some(gid))
            .map_err(|e| format!("{}: {e}", dir().display()))?;
    }
    let _l = lock()?;
    File::create(at("enabled")).map_err(|e| format!("enabled: {e}"))?;
    give_to_folder_owner()?;
    println!("face recognition is on");
    Ok(())
}

fn turn_off() -> Result<(), String> {
    if !dir().exists() {
        println!("face recognition is off");
        return Ok(());
    }
    // Stop first, so the screen shows it at once and no new run starts; a
    // running sync finishes its part before the lock is free.
    remove(&at("enabled"))?;
    let _l = lock()?;
    // First what was learned about the family: it goes whatever the photo
    // service says. The map stays until everything made there is gone too.
    store::erase(&at("knowledge.txt")).map_err(|e| e.to_string())?;
    erase_files(false)?;
    match load_map() {
        Ok(mut m) if m != immich::Map::default() => {
            let r = immich::remove_everything(&mut api()?, &mut m);
            // What is still left, so `off` can be run again to finish.
            save_map(&m)?;
            r.map_err(|e| format!("{e} (run `alp-faces off` again)"))?;
        }
        Ok(_) => {}
        // Nothing can be found with it any more, today or later.
        Err(e) => eprintln!("alp-faces: {e}; people made in the gallery may stay there"),
    }
    // No answer comes into the inbox behind this (audit K014-02).
    let _inbox = inbox_lock()?;
    erase_files(true)?;
    println!("face recognition is off; face data erased");
    Ok(())
}

/// Removes a file; one that is not there is fine.
fn remove(p: &Path) -> Result<(), String> {
    match fs::remove_file(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", p.display())),
        _ => Ok(()),
    }
}

/// Removes the face files and any half-written copy of them; the map of what
/// was made in the photo service only `with_map`.
fn erase_files(with_map: bool) -> Result<(), String> {
    // The face files and any half-written copy of them.
    let unread = |e: std::io::Error| format!("{}: {e}", dir().display());
    for e in fs::read_dir(dir()).map_err(unread)? {
        // One that cannot be read is not "erased" (audit K014-03).
        let e = e.map_err(unread)?;
        let name = e.file_name();
        let name = name.to_string_lossy();
        if name.ends_with(".tmp")
            || (with_map && name == "immich.txt")
            || [
                "photos.log",
                "photos.bin",
                "last-full",
                "settled",
                "questions.txt",
                "answered",
                "inbox.txt",
                INBOX_TAKEN,
            ]
            .contains(&name.as_ref())
        {
            remove(&e.path())?;
        }
    }
    Ok(())
}

fn status() -> Result<(), String> {
    if !enabled() {
        println!("{}", json!({"enabled": false}));
        return Ok(());
    }
    let s = load_state()?;
    let faces = s.p.face_count();
    println!(
        "{}",
        json!({"enabled": true, "photos_analysed": s.p.len(), "faces": faces,
               "people": s.k.people.len(), "suggested_groups": s.m.groups.len()})
    );
    Ok(())
}

fn sync(a: &Args) -> Result<(), String> {
    // From the first moment: waiting and starting are part of the time.
    let until = std::time::Instant::now()
        .checked_add(std::time::Duration::from_secs(a.minutes.saturating_mul(60)));
    if !enabled() {
        return Ok(());
    }
    let _l = lock()?;
    // Turned off while this waited: `off` has erased everything (audit K014-02).
    if !enabled() {
        return Ok(());
    }
    // Written again when nothing is left to do: a run that was cut off
    // decides at the next one.
    let settled = at("settled").exists();
    remove(&at("settled"))?;
    let mut s = load_state()?;
    let mut m = load(a)?;
    let mut api = api()?;
    finish_off(&mut s.m, Some(&mut api))?;
    // Answers given on the screen since the last run go into this decision.
    let mut qs = load_questions()?;
    let before = inbox_take()?;
    let mut answered = at("answered").exists() || !before.is_empty();
    inbox_back(&apply_pending(
        &mut s,
        &mut qs,
        Some(&mut api),
        before,
        None,
        &mut Vec::new(),
    ))?;
    // On the disk before the long part: they were taken out of the inbox.
    if answered {
        save_state(&mut s)?;
        save_text("questions.txt", &review::encode_questions(&qs))?;
        mark_answered()?;
        inbox_done()?;
    }
    let mut analyse = |bytes: &[u8]| -> Result<(u32, u32, Vec<model::Observation>), String> {
        let img = image::decode_jpeg(bytes)?;
        let obs = model::analyse(&mut m.det, &mut m.emb, &img, &QualityLimits::default())
            .map_err(|e| e.to_string())?;
        Ok((img.width as u32, img.height as u32, obs))
    };
    let mut progress = Progress {
        map_at: std::time::Instant::now(),
    };
    let limits = immich::Limits {
        photos: a.limit,
        until,
    };
    // Once a day: decide again over everything and re-read every person.
    let full = fs::metadata(at("last-full"))
        .and_then(|m| m.modified())
        .map(|t| t.elapsed().map_or(true, |e| e.as_secs() > 24 * 3600))
        .unwrap_or(true);
    let result = immich::sync_once(
        &mut api,
        &mut analyse,
        &mut s.m,
        &mut s.k,
        &mut s.p,
        &Settings::default(),
        limits,
        full,
        answered,
        !settled,
        &mut progress,
    );
    let decided = result
        .as_ref()
        .ok()
        .filter(|r| r.organised)
        .map(|r| r.questions.clone());
    // The answers given before this run are now in the decision.
    answered &= decided.is_none();
    // Answers given on the screen while this run worked: kept now, decided
    // at the next run.
    let during = inbox_take()?;
    if !during.is_empty() {
        answered = true;
    }
    inbox_back(&take_in(&mut s, &mut qs, decided, Some(&mut api), during))?;
    // Saved even after an error: the map must match what the photo service has.
    save_state(&mut s)?;
    save_text("questions.txt", &review::encode_questions(&qs))?;
    // Only after the rest is saved: without it nothing would be decided
    // again when a save fails (audit K014-04).
    if answered {
        mark_answered()?;
    } else {
        remove(&at("answered"))?;
    }
    inbox_done()?;
    if !answered && result.as_ref().is_ok_and(|r| r.settled) {
        File::create(at("settled")).map_err(|e| format!("settled: {e}"))?;
        give_to_folder_owner()?;
    }
    if full && result.is_ok() {
        File::create(at("last-full")).map_err(|e| format!("last-full: {e}"))?;
        give_to_folder_owner()?;
    }
    let r = result.map_err(|e| e.to_string())?;
    println!(
        "{}",
        json!({"photos_total": r.photos_total, "photos_done": r.photos_done,
               "photos_waiting": r.photos_waiting, "organised": r.organised, "analysed": r.analysed,
               "unreadable": r.unreadable, "no_preview": r.no_preview, "family_changes": r.family_changes,
               "created_faces": r.created_faces, "moved_faces": r.moved_faces, "deleted_faces": r.deleted_faces})
    );
    Ok(())
}

fn face_json(f: Option<&review::FaceRef>) -> serde_json::Value {
    f.map_or(
        serde_json::Value::Null,
        |f| json!({"asset": f.asset, "x": f.x, "y": f.y, "w": f.w, "h": f.h}),
    )
}

fn need_on() -> Result<(), String> {
    if enabled() {
        Ok(())
    } else {
        Err("face recognition is off".into())
    }
}

fn show_review() -> Result<(), String> {
    if !enabled() {
        println!("{}", json!({"enabled": false}));
        return Ok(());
    }
    let s = load_state()?;
    let mut r = review::review(&s.k, &s.m, &s.p, &load_questions()?);
    let pending = inbox_peek()?;
    review::hide_pending(&mut r, &pending);
    let people: Vec<_> = r
        .people
        .iter()
        .map(|p| {
            json!({"id": p.id, "name": p.name, "photos": p.photos, "hidden": p.hidden,
                        "face": face_json(p.face.as_ref())})
        })
        .collect();
    let groups: Vec<_> = r
        .groups
        .iter()
        .map(|g| json!({"id": g.id, "faces": g.faces, "face": face_json(g.face.as_ref())}))
        .collect();
    let questions: Vec<_> = r
        .questions
        .iter()
        .map(|q| {
            json!({"key": q.key, "person": q.person, "name": q.name, "faces": q.faces,
                        "face": face_json(q.face.as_ref())})
        })
        .collect();
    println!(
        "{}",
        json!({"enabled": true, "people": people, "groups": groups,
               "more_groups": r.more_groups, "questions": questions,
               "photos_analysed": s.p.len(),
               "answered": at("answered").exists() || !pending.is_empty()})
    );
    Ok(())
}

/// The screen's answers (`rename`, `name-group`, `answer`, `delete-person`):
/// done at once when the face files are free, else kept in the inbox for the
/// running sync, so the screen never waits for it.
fn screen_answer(cmd: &str, a: &Args) -> Result<(), String> {
    use review::{Answer, Pending};
    let num = |s: &String, what: &str| s.parse::<u64>().map_err(|_| format!("bad {what} number"));
    let name = |s: &String| review::clean_name(s).map_err(|e| e.to_string());
    let p = match (cmd, &a.rest[..]) {
        ("rename", [id, n]) => Pending::Rename(num(id, "person")?, name(n)?),
        ("name-group", [g, n]) => {
            if !immich::is_uuid(g) {
                return Err("bad group".into());
            }
            Pending::NameGroup(g.clone(), name(n)?)
        }
        ("answer", [key, w, person @ ..]) if person.len() <= 1 => Pending::Answer(
            num(key, "face")?,
            Answer::parse(w).ok_or("answer is yes, no or not-a-face")?,
            person.first().map(|p| num(p, "person")).transpose()?,
        ),
        ("delete-person", [id]) => Pending::Delete(num(id, "person")?, a.forget_faces),
        ("merge", [from, into]) => Pending::Merge(num(from, "person")?, num(into, "person")?),
        _ => return Err(USAGE.to_owned()),
    };
    need_on()?;
    // The question may have changed since the screen drew it: the answer is
    // never given to another one.
    if let Pending::Answer(key, _, Some(person)) = &p
        && !review::asks(&load_questions()?, *key, Some(*person))
    {
        println!("{}", json!({"changed": true}));
        return Ok(());
    }
    let Some(_l) = try_lock()? else {
        let l = inbox_lock()?;
        need_on()?;
        inbox_write(&p)?;
        drop(l);
        println!("{}", json!({"queued": true}));
        return Ok(());
    };
    need_on()?;
    let mut s = load_state()?;
    let mut qs = load_questions()?;
    let mut api = api().ok();
    finish_off(&mut s.m, api.as_mut())?;
    // Older answers first, in the order they were given.
    let mut all = inbox_take()?;
    all.push(p.clone());
    // alpd stops this program after two minutes (ANSWER_SECS), and then
    // nothing is saved: what takes longer is finished by the next run.
    let until = std::time::Instant::now().checked_add(std::time::Duration::from_secs(60));
    let left = apply_pending(&mut s, &mut qs, api.as_mut(), all, until, &mut Vec::new());
    save_state(&mut s)?;
    save_text("questions.txt", &review::encode_questions(&qs))?;
    mark_answered()?;
    inbox_back(&left)?;
    inbox_done()?;
    give_to_folder_owner()?;
    if let Some((_, e)) = left.iter().find(|(x, _)| *x == p) {
        // Kept for the next run (the photo service did not answer).
        println!("{}", json!({"queued": true, "reason": e}));
    } else {
        println!("{}", json!({"done": true}));
    }
    Ok(())
}

/// The person, the group or the question an answer is about.
fn about(p: &review::Pending) -> (Option<u64>, Option<u64>, Option<&str>) {
    use review::Pending;
    match p {
        Pending::Rename(id, _) | Pending::Delete(id, _) | Pending::Merge(id, _) => {
            (Some(*id), None, None)
        }
        Pending::Answer(key, _, _) => (None, Some(*key), None),
        Pending::NameGroup(g, _) => (None, None, Some(g)),
    }
}

/// Takes in the answers given while a run worked.
fn take_in(
    s: &mut State,
    qs: &mut Vec<alp_faces::family::Question>,
    decided: Option<Vec<alp_faces::family::Question>>,
    api: Option<&mut immich::Http>,
    during: Vec<review::Pending>,
) -> Vec<(review::Pending, String)> {
    // First against the questions they were given for.
    let mut merged = Vec::new();
    let left = apply_pending(s, qs, api, during, None, &mut merged);
    if let Some(mut d) = decided {
        for q in &mut d {
            q.person = review::now_is(&merged, q.person);
        }
        // What was just answered is not asked again.
        d.retain(|q| {
            !q.faces.is_empty()
                && q.faces.iter().all(|f| {
                    !s.k.confirmed.contains_key(f)
                        && !s.k.not_faces.contains(f)
                        && !s.k.rejected.contains(&(*f, q.person))
                })
        });
        *qs = d;
    }
    left
}

/// Applies answers; returns those to try again later (the photo service
/// did not answer) with the reason. Answers about something that is gone
/// are dropped. Removing a person stops at `until`. `merged` gets the people
/// that became another one (from, into).
fn apply_pending(
    s: &mut State,
    qs: &mut Vec<alp_faces::family::Question>,
    mut api: Option<&mut immich::Http>,
    all: Vec<review::Pending>,
    until: Option<std::time::Instant>,
    merged: &mut Vec<(u64, u64)>,
) -> Vec<(review::Pending, String)> {
    use review::{Pending, ReviewError};
    let mut left: Vec<(Pending, String)> = Vec::new();
    for p in all {
        // Behind one about the same person or group that has to wait.
        let waits = left.iter().find(|(x, _)| {
            about(x) == about(&p)
                // One that is merged with another is about both.
                || matches!(x, Pending::Merge(_, i) if about(&p).0 == Some(*i))
                || matches!(p, Pending::Merge(_, i) if about(x).0 == Some(i))
        });
        if let Some(why) = waits.map(|(_, e)| e.clone()) {
            left.push((p, why));
            continue;
        }
        let r: Result<(), String> = match &p {
            Pending::Answer(k, w, person) => {
                let person = person.map(|p| review::now_is(merged, p));
                match review::answer(&mut s.k, qs, *k, person, *w) {
                    Ok(()) | Err(ReviewError::NoSuchQuestion(_)) => Ok(()),
                    Err(e) => Err(e.to_string()),
                }
            }
            Pending::NameGroup(g, n) => match api.as_deref_mut() {
                None => Err("no key for the photo service".into()),
                Some(api) => match review::name_group(api, &mut s.m, &mut s.k, g, n) {
                    Ok(_) | Err(ReviewError::NoSuchGroup | ReviewError::BadName) => Ok(()),
                    Err(e) => Err(e.to_string()),
                },
            },
            Pending::Rename(id, n) => match api.as_deref_mut() {
                None => Err("no key for the photo service".into()),
                Some(api) => match review::rename(api, &s.m, &mut s.k, *id, n) {
                    Ok(()) | Err(ReviewError::NoSuchPerson(_) | ReviewError::BadName) => Ok(()),
                    Err(e) => Err(e.to_string()),
                },
            },
            Pending::Merge(from, into) => match api.as_deref_mut() {
                None => Err("no key for the photo service".into()),
                Some(api) => immich::merge_people(api, &mut s.m, &mut s.k, qs, *from, *into)
                    .map(|done| merged.extend(done.then_some((*from, *into))))
                    .map_err(|e| e.to_string()),
            },
            Pending::Delete(id, forget) => {
                if !s.k.people.contains_key(id) {
                    Ok(())
                } else {
                    match api.as_deref_mut() {
                        None => Err("no key for the photo service".into()),
                        Some(api) => {
                            let (m, k, p) = (&mut s.m, &mut s.k, &mut s.p);
                            immich::delete_person(api, m, k, p, *id, *forget, until)
                                .map(|()| qs.retain(|q| q.person != *id))
                                .map_err(|e| e.to_string())
                        }
                    }
                }
            }
        };
        if let Err(e) = r {
            left.push((p, e));
        }
    }
    left
}

/// The face files' lock when it is free; `None` while a sync holds it.
fn try_lock() -> Result<Option<File>, String> {
    let path = at(".lock");
    let f = File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    match f.try_lock() {
        Ok(()) => Ok(Some(f)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(e)) => Err(format!("{}: {e}", path.display())),
    }
}

/// The inbox's own short lock: held only while a line is added or the
/// inbox is taken, never while anything else runs.
fn inbox_lock() -> Result<File, String> {
    let path = at(".inbox.lock");
    let f = File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    f.lock().map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(f)
}

/// Puts back what could not be done, before anything that came since: the
/// order the family gave it in stays.
fn inbox_back(left: &[(review::Pending, String)]) -> Result<(), String> {
    if left.is_empty() {
        return Ok(());
    }
    let _l = inbox_lock()?;
    let mut text: String = left
        .iter()
        .map(|(p, _)| format!("{}\n", p.encode()))
        .collect();
    text.push_str(&read_or_empty("inbox.txt")?);
    save_text("inbox.txt", &text)
}

fn read_or_empty(name: &str) -> Result<String, String> {
    match fs::read_to_string(at(name)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        r => r.map_err(|e| format!("{name}: {e}")),
    }
}

/// Adds a line; the caller holds the inbox's lock.
fn inbox_write(p: &review::Pending) -> Result<(), String> {
    review::append(&at("inbox.txt"), p).map_err(|e| format!("inbox.txt: {e}"))?;
    give_to_folder_owner()
}

/// Answers taken out of the inbox and not saved yet: they stay on the disk
/// until [`inbox_done`], so a run that is cut off loses none (audit K014-01).
/// Doing one twice changes nothing.
const INBOX_TAKEN: &str = "inbox-taken.txt";

/// Everything in the inbox, which is emptied, after what an earlier run took
/// and did not finish.
fn inbox_take() -> Result<Vec<review::Pending>, String> {
    let _l = inbox_lock()?;
    let new = read_or_empty("inbox.txt")?;
    let mut text = read_or_empty(INBOX_TAKEN)?;
    if !new.is_empty() {
        review::end_line(&mut text);
        text.push_str(&new);
        save_text(INBOX_TAKEN, &text)?;
        remove(&at("inbox.txt"))?;
    }
    Ok(review::Pending::decode_all(&text))
}

/// What [`inbox_take`] gave is saved, or back in the inbox.
fn inbox_done() -> Result<(), String> {
    remove(&at(INBOX_TAKEN))
}

/// The inbox as it is, for the page (nothing is taken).
fn inbox_peek() -> Result<Vec<review::Pending>, String> {
    let mut text = read_or_empty(INBOX_TAKEN)?;
    review::end_line(&mut text);
    text.push_str(&read_or_empty("inbox.txt")?);
    Ok(review::Pending::decode_all(&text))
}

/// The user and group ids of `name` from /etc/passwd, if it exists.
fn user_ids(name: &str) -> Option<(u32, u32)> {
    let passwd = fs::read_to_string("/etc/passwd").ok()?;
    passwd.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.len() >= 4 && f[0] == name).then(|| Some((f[2].parse().ok()?, f[3].parse().ok()?)))?
    })
}

fn running_as_root() -> bool {
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("Uid:"))
                .map(|l| l.split_whitespace().nth(2) == Some("0"))
        })
        .unwrap_or(false)
}

/// When alpd runs a command as root, the files it wrote are handed to the
/// folder's owner (the service user), so the timer's runs can still use them.
fn give_to_folder_owner() -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    if !running_as_root() {
        return Ok(());
    }
    let d = dir();
    let m = fs::metadata(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    if m.uid() == 0 {
        return Ok(());
    }
    for e in fs::read_dir(&d)
        .map_err(|e| format!("{}: {e}", d.display()))?
        .flatten()
    {
        // Never follow a link: lchown changes the link itself.
        std::os::unix::fs::lchown(e.path(), Some(m.uid()), Some(m.gid()))
            .map_err(|err| format!("{}: {err}", e.path().display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alp_faces::family::Question;
    use review::{Answer, Pending};

    /// The family answered what was on the screen, not what the run decided
    /// meanwhile.
    #[test]
    fn answers_given_during_a_run_go_to_the_questions_they_saw() {
        let mut s = State {
            k: Default::default(),
            p: Default::default(),
            m: Default::default(),
        };
        let (dana, avi) = (s.k.new_person("Dana"), s.k.new_person("Avi"));
        let of = |faces, person| Question {
            faces,
            person,
            similarity: 0.4,
        };
        let q = |face, person| of(vec![face], person);
        // Face 1 asked about Dana; face 2's question is gone afterwards.
        let mut qs = vec![q(1, dana), q(2, dana)];
        let during = vec![
            Pending::Answer(1, Answer::Yes, None),
            Pending::Answer(2, Answer::Yes, Some(dana)),
        ];
        let left = take_in(
            &mut s,
            &mut qs,
            Some(vec![q(1, avi), of(vec![4, 2], avi), q(3, avi)]),
            None,
            during,
        );
        assert!(left.is_empty());
        assert_eq!(
            (s.k.confirmed.get(&1), s.k.confirmed.get(&2)),
            (Some(&dana), Some(&dana))
        );
        // An answered face is not asked again, also not behind another one.
        assert_eq!(qs, [q(3, avi)]);
    }

    /// Two people became one while a run worked: answers that still name the
    /// first one count for the other, and so do the run's new questions.
    #[test]
    fn a_merge_during_a_run_reaches_answers_and_new_questions() {
        let mut s = State {
            k: Default::default(),
            p: Default::default(),
            m: Default::default(),
        };
        let (dana, other) = (s.k.new_person("Dana"), s.k.new_person("Dana B"));
        let q = |face, person| Question {
            faces: vec![face],
            person,
            similarity: 0.4,
        };
        let mut qs = vec![q(1, other), q(2, other)];
        // Neither is in the photo service yet: nothing is sent to it.
        let mut api = immich::Http::new("none");
        let during = vec![
            Pending::Merge(other, dana),
            Pending::Answer(1, Answer::Yes, Some(other)),
            Pending::Answer(2, Answer::No, Some(other)),
        ];
        let decided = Some(vec![q(2, other), q(3, other)]);
        let left = take_in(&mut s, &mut qs, decided, Some(&mut api), during);
        assert!(left.is_empty());
        assert_eq!(s.k.confirmed.get(&1), Some(&dana));
        assert!(s.k.rejected.contains(&(2, dana)));
        assert_eq!(qs, [q(3, dana)]);
    }
}
