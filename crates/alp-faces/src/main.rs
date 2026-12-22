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
//! alp-faces answer FACE yes|no|not-a-face
//! ```
//!
//! `review` prints what the box's screen shows (people, suggested groups,
//! questions) as JSON; `rename`, `name-group` and `answer` are the family's
//! answers from that screen (`alp_faces::review`). An answer is kept at
//! once and marks the next `sync` to decide again.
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

use alp_faces::detect::QualityLimits;
use alp_faces::eval::{self, Labelled};
use alp_faces::family::{Face, Settings};
use alp_faces::model::{self, AURAFACE, MODEL_DIR, YUNET};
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

fn parse(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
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
            _ => a.rest.push(x),
        }
    }
    Ok(a)
}

const USAGE: &str =
    "usage: alp-faces check-models|scan|eval|on|off|status|sync|delete-person [options] ...";

fn main() -> ExitCode {
    let mut argv = std::env::args().skip(1);
    let cmd = argv.next().unwrap_or_default();
    let args = match parse(argv) {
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
        "delete-person" => delete_person(&args),
        "review" => show_review(),
        "rename" => rename(&args),
        "name-group" => name_group(&args),
        "answer" => answer(&args),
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

fn load(a: &Args) -> Result<Models, String> {
    onnx::init(&a.runtime).map_err(|e| format!("{e} (runtime {})", a.runtime))?;
    Ok(Models {
        det: onnx::Yunet::load(&a.models, a.threads).map_err(|e| e.to_string())?,
        emb: onnx::AuraFace::load(&a.models, a.threads).map_err(|e| e.to_string())?,
    })
}

fn analyse(m: &mut Models, path: &Path) -> Result<Vec<model::Observation>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let img = image::decode_jpeg(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    model::analyse(&mut m.det, &mut m.emb, &img, &QualityLimits::default())
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn scan(a: &Args) -> Result<(), String> {
    if a.rest.is_empty() {
        return Err("scan needs at least one JPEG".into());
    }
    let mut m = load(a)?;
    for p in &a.rest {
        let obs = analyse(&mut m, Path::new(p))?;
        let faces: Vec<_> = obs
            .iter()
            .map(|o| {
                let d = &o.detection;
                json!({"box": [d.x, d.y, d.w, d.h], "score": d.score, "good": o.good, "turn": o.quality.turn})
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
    let mut people: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("{dir}: {e}"))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    people.sort();
    let mut m = load(a)?;
    let mut faces = Vec::new();
    let (mut photos, mut skipped) = (0u64, 0u64);
    for person in &people {
        let label = person
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut files: Vec<PathBuf> = std::fs::read_dir(person)
            .map_err(|e| format!("{}: {e}", person.display()))?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.extension().is_some_and(|x| {
                    x.eq_ignore_ascii_case("jpg") || x.eq_ignore_ascii_case("jpeg")
                })
            })
            .collect();
        files.sort();
        for f in files {
            photos += 1;
            let obs = match analyse(&mut m, &f) {
                Ok(o) => o,
                Err(e) => {
                    eprintln!("skipped: {e}");
                    skipped += 1;
                    continue;
                }
            };
            // A labelled photo may show other people too: keep only photos
            // with exactly one face, so every label is right.
            let [o] = obs.as_slice() else {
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

fn load_state() -> Result<State, String> {
    let m = match fs::read_to_string(at("immich.txt")) {
        Ok(t) => immich::Map::decode(&t).map_err(|e| e.to_string())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => immich::Map::default(),
        Err(e) => return Err(format!("immich.txt: {e}")),
    };
    Ok(State {
        k: store::load(&at("knowledge.txt")).map_err(|e| e.to_string())?,
        p: photos::load(&at("photos.log")).map_err(|e| e.to_string())?,
        m,
    })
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
    fs::rename(&tmp, at(name)).map_err(|e| format!("{name}: {e}"))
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
    Ok(())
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
    let _l = lock()?;
    // Stop first, so a timer run cannot start again half way.
    let _ = fs::remove_file(at("enabled"));
    let mut s = load_state()?;
    if !s.m.faces.is_empty() || !s.m.people.is_empty() || !s.m.groups.is_empty() {
        let r = immich::remove_everything(&mut api()?, &mut s.m);
        // Keep the map of whatever is still left in the photo service, so
        // `off` can be run again to finish.
        save_map(&s.m)?;
        r.map_err(|e| format!("{e} (run `alp-faces off` again)"))?;
    }
    store::erase(&at("knowledge.txt")).map_err(|e| e.to_string())?;
    // The face files and any half-written copy of them.
    for e in fs::read_dir(dir())
        .map_err(|e| format!("{}: {e}", dir().display()))?
        .flatten()
    {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if name.ends_with(".tmp")
            || [
                "photos.log",
                "photos.bin",
                "immich.txt",
                "last-full",
                "questions.txt",
                "answered",
            ]
            .contains(&name.as_ref())
        {
            fs::remove_file(e.path()).map_err(|err| format!("{}: {err}", e.path().display()))?;
        }
    }
    println!("face recognition is off; face data erased");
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
    if !enabled() {
        return Ok(());
    }
    let _l = lock()?;
    let mut s = load_state()?;
    let mut m = load(a)?;
    let mut analyse = |bytes: &[u8]| -> Result<(u32, u32, Vec<model::Observation>), String> {
        let img = image::decode_jpeg(bytes)?;
        let obs = model::analyse(&mut m.det, &mut m.emb, &img, &QualityLimits::default())
            .map_err(|e| e.to_string())?;
        Ok((img.width as u32, img.height as u32, obs))
    };
    let mut checkpoint = |p: &mut photos::Photos| {
        if let Err(e) = photos::flush(&at("photos.log"), p) {
            eprintln!("alp-faces: progress not saved: {e}");
        }
    };
    let mut api = api()?;
    let limits = immich::Limits {
        photos: a.limit,
        until: Some(std::time::Instant::now() + std::time::Duration::from_secs(a.minutes * 60)),
    };
    // Once a day: decide again over everything and re-read every person.
    let full = fs::metadata(at("last-full"))
        .and_then(|m| m.modified())
        .map(|t| t.elapsed().map_or(true, |e| e.as_secs() > 24 * 3600))
        .unwrap_or(true);
    let answered = at("answered").exists();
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
        &mut checkpoint,
    );
    // Saved even after an error: the map must match what the photo service has.
    save_state(&mut s)?;
    if let Ok(r) = &result
        && r.organised
    {
        save_text("questions.txt", &review::encode_questions(&r.questions))?;
        // The answers given before this run are now in the decision.
        let _ = fs::remove_file(at("answered"));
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
               "unreadable": r.unreadable, "family_changes": r.family_changes,
               "created_faces": r.created_faces, "moved_faces": r.moved_faces, "deleted_faces": r.deleted_faces})
    );
    Ok(())
}

fn delete_person(a: &Args) -> Result<(), String> {
    let [id] = a.rest.as_slice() else {
        return Err("delete-person needs the person's number".into());
    };
    let person: u64 = id.parse().map_err(|_| "bad person number")?;
    let _l = lock()?;
    let mut s = load_state()?;
    if !s.k.people.contains_key(&person) {
        return Err(format!("no person {person}"));
    }
    let r = immich::delete_person(
        &mut api()?,
        &mut s.m,
        &mut s.k,
        &mut s.p,
        person,
        a.forget_faces,
    );
    save_state(&mut s)?;
    r.map_err(|e| e.to_string())?;
    // Questions about them go too.
    let mut qs = load_questions()?;
    qs.retain(|q| q.person != person);
    save_text("questions.txt", &review::encode_questions(&qs))?;
    give_to_folder_owner()?;
    println!("person {person} deleted");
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
    let r = review::review(&s.k, &s.m, &s.p, &load_questions()?);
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
               "photos_analysed": s.p.len(), "answered": at("answered").exists()})
    );
    Ok(())
}

fn rename(a: &Args) -> Result<(), String> {
    let [id, name] = a.rest.as_slice() else {
        return Err("rename needs the person's number and the new name".into());
    };
    let person: u64 = id.parse().map_err(|_| "bad person number")?;
    need_on()?;
    let _l = lock()?;
    let mut s = load_state()?;
    review::rename(&mut api()?, &s.m, &mut s.k, person, name).map_err(|e| e.to_string())?;
    save_state(&mut s)?;
    println!("person {person} renamed");
    Ok(())
}

fn name_group(a: &Args) -> Result<(), String> {
    let [group, name] = a.rest.as_slice() else {
        return Err("name-group needs the group and a name".into());
    };
    need_on()?;
    let _l = lock()?;
    let mut s = load_state()?;
    let p = review::name_group(&mut api()?, &mut s.m, &mut s.k, group, name)
        .map_err(|e| e.to_string())?;
    // Saved before the mark: a crash between the two only skips a decision.
    save_state(&mut s)?;
    mark_answered()?;
    println!("{}", json!({"person": p}));
    Ok(())
}

fn answer(a: &Args) -> Result<(), String> {
    let [key, what] = a.rest.as_slice() else {
        return Err("answer needs the question's face and yes, no or not-a-face".into());
    };
    let key: u64 = key.parse().map_err(|_| "bad face number")?;
    let what = review::Answer::parse(what).ok_or("answer is yes, no or not-a-face")?;
    need_on()?;
    let _l = lock()?;
    let mut s = load_state()?;
    let mut qs = load_questions()?;
    review::answer(&mut s.k, &mut qs, key, what).map_err(|e| e.to_string())?;
    store::save(&at("knowledge.txt"), &s.k).map_err(|e| e.to_string())?;
    save_text("questions.txt", &review::encode_questions(&qs))?;
    mark_answered()?;
    give_to_folder_owner()?;
    println!("answered");
    Ok(())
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
