// SPDX-License-Identifier: AGPL-3.0-or-later
//! `alp-faces`: run the face models from the command line (ADR 0052).
//!
//! ```text
//! alp-faces check-models [--models DIR]
//! alp-faces scan [--models DIR] [--runtime LIB] [--threads N] PHOTO.jpg...
//! alp-faces eval [--models DIR] [--runtime LIB] [--threads N] [--confirm N] FOLDER
//! ```
//!
//! `eval` reads `FOLDER/<person>/*.jpg` (one folder per person) and prints
//! the accuracy report of `alp_faces::eval`. The runtime library defaults to
//! `ORT_DYLIB_PATH`, else Debian's `libonnxruntime.so.1.21`.

use alp_faces::detect::QualityLimits;
use alp_faces::eval::{self, Labelled};
use alp_faces::family::{Face, Settings};
use alp_faces::model::{self, AURAFACE, MODEL_DIR, YUNET};
use alp_faces::{image, onnx};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

struct Args {
    models: PathBuf,
    runtime: String,
    threads: usize,
    confirm: usize,
    rest: Vec<String>,
}

fn parse(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut a = Args {
        models: PathBuf::from(MODEL_DIR),
        runtime: std::env::var("ORT_DYLIB_PATH")
            .unwrap_or_else(|_| onnx::DEFAULT_RUNTIME.to_owned()),
        threads: 2,
        confirm: 3,
        rest: Vec::new(),
    };
    while let Some(x) = it.next() {
        let mut val = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        match x.as_str() {
            "--models" => a.models = PathBuf::from(val("--models")?),
            "--runtime" => a.runtime = val("--runtime")?,
            "--threads" => a.threads = val("--threads")?.parse().map_err(|_| "bad --threads")?,
            "--confirm" => a.confirm = val("--confirm")?.parse().map_err(|_| "bad --confirm")?,
            _ => a.rest.push(x),
        }
    }
    Ok(a)
}

const USAGE: &str = "usage: alp-faces check-models|scan|eval [--models DIR] [--runtime LIB] [--threads N] [--confirm N] ...";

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
                    embedding: o.embedding.clone(),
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
