// SPDX-License-Identifier: AGPL-3.0-or-later
//! `alp-ml`: the smart search model server (ADR 0056).
//!
//! alp-ml serve [--listen ADDR] [--models DIR] [--runtime LIB] [--threads N]
//!              [--idle-minutes N] [--keep-text] [--model NAME | --rating N]
//!              [--memory-bytes N]
//!              [--card-models DIR] [--card-status FILE]
//! alp-ml card-check --card-models DIR [--runtime LIB] [--models DIR]
//!              [--threads N] [--rating N] [--memory-bytes N]
//! alp-ml check [--models DIR] [--rating N]
//! alp-ml tokens [--models DIR] TEXT
//! alp-ml embed-text [--models DIR] [--runtime LIB] [--rating N] TEXT
//! alp-ml embed-image [--models DIR] [--runtime LIB] [--rating N] PHOTO.jpg
//! alp-ml immich-config [--rating N] [--url URL]  < immich.json > out.json
//! alp-ml pixels SIDE PHOTO.jpg OUT        (the picture model's input, raw
//!                                          little-endian f32, [3, SIDE, SIDE])
//!
//! `serve` only listens on a loopback address. `--rating` (the box's
//! hardware rating, ADR 0050) picks the model: none below 4, small for 4
//! to 6, medium for 7 and up, stepped down when the memory (MemTotal, or
//! `--memory-bytes`) cannot hold it (ADR 0056). Without `--rating`, the
//! small model is used. `--model` names it instead (the photo service's
//! name): alpd has chosen already, and in its unit `serve` cannot read
//! the memory.
//! `--card-models` looks at photos on the graphics card (ADR 0060), with
//! the runtime that can (`--runtime`); `card-check` runs the model once on
//! the card and on the processor and prints what it found as JSON.
//! `tokens`, `embed-text` and `embed-image` are for checking the models
//! against the reference (the test task).

use alp_ml::card::{self, Status};
use alp_ml::health::Health;
use alp_ml::models::{self, Spec};
use alp_ml::protocol::Engine;
use alp_ml::{cardcheck, engine, http, immich_config, server, tokenizer};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Args {
    command: String,
    listen: SocketAddr,
    models: PathBuf,
    runtime: String,
    threads: usize,
    idle_minutes: u64,
    rating: Option<u8>,
    model: Option<Spec>,
    memory: Option<u64>,
    url: String,
    keep_text: bool,
    card_models: Option<PathBuf>,
    card_status: Option<PathBuf>,
    rest: Vec<String>,
}

fn parse() -> Result<Args, String> {
    let mut it = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned());
    let command = it.next().ok_or(
        "no command (serve, check, card-check, tokens, embed-text, embed-image, immich-config)",
    )?;
    let mut a = Args {
        command,
        listen: "127.0.0.1:3003"
            .parse()
            .map_err(|_| "bad default address")?,
        models: PathBuf::from(models::MODEL_DIR),
        runtime: alp_faces::onnx::DEFAULT_RUNTIME.to_string(),
        threads: 2,
        idle_minutes: 10,
        rating: None,
        model: None,
        memory: None,
        url: immich_config::DEFAULT_URL.to_string(),
        keep_text: false,
        card_models: None,
        card_status: None,
        rest: Vec::new(),
    };
    while let Some(arg) = it.next() {
        let mut val = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "--listen" => a.listen = val("--listen")?.parse().map_err(|_| "bad --listen")?,
            "--models" => a.models = PathBuf::from(val("--models")?),
            "--runtime" => a.runtime = val("--runtime")?,
            "--threads" => a.threads = val("--threads")?.parse().map_err(|_| "bad --threads")?,
            "--idle-minutes" => {
                a.idle_minutes = val("--idle-minutes")?
                    .parse()
                    .ok()
                    // A year at most: it is counted in seconds later.
                    .filter(|m| *m <= 366 * 24 * 60)
                    .ok_or("bad --idle-minutes")?;
            }
            "--rating" => {
                let r: u8 = val("--rating")?.parse().map_err(|_| "bad --rating")?;
                if !(1..=10).contains(&r) {
                    return Err("--rating is 1 to 10".into());
                }
                a.rating = Some(r);
            }
            "--model" => {
                let name = val("--model")?;
                a.model =
                    Some(models::by_immich_name(&name).ok_or(format!("unknown model {name}"))?);
            }
            "--memory-bytes" => {
                a.memory = Some(
                    val("--memory-bytes")?
                        .parse()
                        .map_err(|_| "bad --memory-bytes")?,
                );
            }
            "--keep-text" => a.keep_text = true,
            "--card-models" => a.card_models = Some(PathBuf::from(val("--card-models")?)),
            "--card-status" => a.card_status = Some(PathBuf::from(val("--card-status")?)),
            "--url" => a.url = val("--url")?,
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            _ => a.rest.push(arg),
        }
    }
    Ok(a)
}

/// The model for the box, or None when the rating or the memory is too low.
fn chosen(a: &Args) -> Result<Option<Spec>, String> {
    if a.model.is_some() {
        return Ok(a.model);
    }
    let Some(r) = a.rating else {
        // The smallest rating that has a model: only the memory decides.
        return Ok(match a.memory {
            Some(m) => models::for_box(4, m),
            None => Some(models::SMALL),
        });
    };
    let memory = match a.memory {
        Some(m) => m,
        None => std::fs::read_to_string("/proc/meminfo")
            .ok()
            .as_deref()
            .and_then(models::mem_total)
            .ok_or("cannot read MemTotal from /proc/meminfo; give --memory-bytes")?,
    };
    Ok(models::for_box(r, memory))
}

fn engine(a: &Args, spec: Spec) -> Result<engine::Onnx, String> {
    alp_faces::onnx::init(&a.runtime).map_err(|e| format!("{} (runtime {})", e.0, a.runtime))?;
    Ok(engine::Onnx::new(
        a.models.clone(),
        a.threads,
        Duration::from_secs(a.idle_minutes.max(1) * 60),
        vec![spec],
    ))
}

/// Looks at photos on the card, unless this card hung since the computer
/// started. A card that hangs cannot be freed from inside this process, so
/// it is written down and the server ends; systemd starts it again, then
/// on the processor.
fn use_card(onnx: &mut engine::Onnx, dir: &Path, status: Option<&Path>) {
    // What cannot be read may say that the card hung (K052-01).
    let before = match status.map(std::fs::read_to_string) {
        Some(Ok(t)) => Some(
            Status::parse(&t)
                .unwrap_or_else(|| Status::Processor("its notes are damaged".to_string())),
        ),
        Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => {
            Some(Status::Processor(format!("its notes cannot be read: {e}")))
        }
        _ => None,
    };
    if let Some(Status::Processor(why)) = before {
        eprintln!("alp-ml: the graphics card stays unused until it is tried again: {why}");
        return;
    }
    let watch = onnx.with_card(dir.to_path_buf(), status.map(Path::to_path_buf));
    let status = status.map(Path::to_path_buf);
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_secs(5));
            if watch.stuck(card::STUCK) {
                eprintln!("alp-ml: the graphics card stopped answering");
                if let Some(p) = &status {
                    Status::Processor("stopped answering".into()).write(p);
                }
                std::process::exit(1);
            }
        }
    });
}

/// Checks the model's files and does what the first search would otherwise
/// wait for. One step at a time, so that photos and searches come between.
fn get_ready(engine: &server::Shared, health: &Health, vision: &Path, spec: &Spec) {
    let step = || {
        let mut g = match engine.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        g.warm()
    };
    // The first step reads the text side and its words, and checks them.
    let first = step().map_err(|e| format!("{e:?}"));
    let files = first.and_then(|done| {
        alp_faces::onnx::read_checked(vision, &spec.vision)
            .map(|_| done)
            .map_err(|e| e.0)
    });
    match &files {
        Ok(_) => eprintln!("alp-ml: the models are complete"),
        Err(e) => eprintln!("alp-ml: the models cannot be used: {e}"),
    }
    health.checked(files.as_ref().map(|_| ()).map_err(Clone::clone));
    let mut done = files.unwrap_or(true);
    while !done {
        std::thread::sleep(Duration::from_millis(20));
        done = match step() {
            Ok(d) => d,
            Err(e) => {
                eprintln!("alp-ml: {e:?}");
                true
            }
        };
    }
}

/// At most `most` bytes: more is no picture and no settings.
fn all_of(from: impl std::io::Read, what: &str, most: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut b = Vec::new();
    from.take(most as u64 + 1)
        .read_to_end(&mut b)
        .map_err(|e| format!("{what}: {e}"))?;
    if b.len() > most {
        return Err(format!("{what}: more than {most} bytes"));
    }
    Ok(b)
}

fn photo(at: &str) -> Result<Vec<u8>, String> {
    let f = std::fs::File::open(at).map_err(|e| format!("{at}: {e}"))?;
    all_of(f, at, http::LIMITS.body)
}

fn one_arg(a: &Args, what: &str) -> Result<String, String> {
    match a.rest.as_slice() {
        [x] => Ok(x.clone()),
        _ => Err(format!("give exactly one {what}")),
    }
}

fn need_model(a: &Args) -> Result<Spec, String> {
    chosen(a)?.ok_or_else(|| "smart search is off: rating below 4 or memory under 3.5 GB".into())
}

fn run(a: &Args) -> Result<(), String> {
    match a.command.as_str() {
        "serve" => {
            if !a.listen.ip().is_loopback() {
                return Err("alp-ml only listens on a loopback address".into());
            }
            let spec = need_model(a)?;
            let mut onnx = engine(a, spec)?;
            onnx.keep_text(a.keep_text);
            if let Some(dir) = &a.card_models {
                // Without it a card that hangs would be used again and again.
                if a.card_status.is_none() {
                    return Err("--card-models needs --card-status".into());
                }
                use_card(&mut onnx, dir, a.card_status.as_deref());
            }
            let e: server::Shared = Arc::new(Mutex::new(alp_ml::search::Search::new(onnx, spec)));
            let tidy = e.clone();
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(30));
                    let mut g = match tidy.lock() {
                        Ok(g) => g,
                        Err(p) => p.into_inner(),
                    };
                    g.unload_idle();
                }
            });
            let l = TcpListener::bind(a.listen).map_err(|err| format!("{}: {err}", a.listen))?;
            eprintln!("alp-ml: serving {} on {}", spec.immich_name, a.listen);
            let health = Arc::new(Health::default());
            let (warm, told) = (e.clone(), health.clone());
            let vision = a.models.join(spec.dir).join(spec.vision.file);
            std::thread::spawn(move || get_ready(&warm, &told, &vision, &spec));
            server::serve(&l, &e, &health, http::LIMITS, server::MAX_CONNECTIONS)
                .map_err(|err| err.to_string())
        }
        "card-check" => {
            let spec = need_model(a)?;
            let dir = a
                .card_models
                .as_ref()
                .ok_or("card-check needs --card-models")?;
            alp_faces::onnx::init(&a.runtime)
                .map_err(|e| format!("{} (runtime {})", e.0, a.runtime))?;
            let c = cardcheck::check(&a.models, dir, &spec, a.threads.max(1));
            println!("{}", serde_json::to_string(&c).map_err(|e| e.to_string())?);
            Ok(())
        }
        "check" => {
            let spec = need_model(a)?;
            for info in [spec.vision, spec.text, spec.tokenizer] {
                let p = a.models.join(spec.dir).join(info.file);
                alp_faces::onnx::read_checked(&p, &info).map_err(|e| e.0)?;
                println!("ok {}", p.display());
            }
            Ok(())
        }
        "tokens" => {
            let spec = need_model(a)?;
            let text = one_arg(a, "text")?;
            let p = a.models.join(spec.dir).join(spec.tokenizer.file);
            let bytes = alp_faces::onnx::read_checked(&p, &spec.tokenizer).map_err(|e| e.0)?;
            let tok = tokenizer::Tokenizer::from_json(&bytes).map_err(|e| e.to_string())?;
            let ids = tok.encode(&text, &tokenizer::SIGLIP2);
            println!(
                "{}",
                serde_json::to_string(&ids).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        "embed-text" | "embed-image" => {
            let spec = need_model(a)?;
            let arg = one_arg(
                a,
                if a.command == "embed-text" {
                    "text"
                } else {
                    "photo"
                },
            )?;
            let mut e = engine(a, spec)?;
            let v = if a.command == "embed-text" {
                e.text(spec.immich_name, &arg)
            } else {
                let bytes = photo(&arg)?;
                e.image(spec.immich_name, &bytes).map(|(v, _, _)| v)
            }
            .map_err(|err| format!("{err:?}"))?;
            println!(
                "{}",
                serde_json::to_string(&v).map_err(|err| err.to_string())?
            );
            Ok(())
        }
        "pixels" => {
            // For checking our picture preparation against the reference.
            let [side, from, out] = a.rest.as_slice() else {
                return Err("give SIDE PHOTO.jpg OUT".into());
            };
            let side: usize = side.parse().map_err(|_| "bad SIDE")?;
            if !(1..=1024).contains(&side) {
                return Err("SIDE is 1 to 1024".into());
            }
            let bytes = photo(from)?;
            alp_ml::picture::check_jpeg(&bytes)?;
            let img = alp_faces::image::decode_jpeg(&bytes)?;
            let v = alp_ml::picture::input(&img, side);
            let raw: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
            std::fs::write(out, raw).map_err(|e| format!("{out}: {e}"))?;
            Ok(())
        }
        "immich-config" => {
            let input = all_of(std::io::stdin(), "the settings", 1 << 20)?;
            let mut cfg: serde_json::Value =
                serde_json::from_slice(&input).map_err(|e| e.to_string())?;
            immich_config::apply(&mut cfg, chosen(a)?.as_ref(), &a.url)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        other => Err(format!("unknown command {other}")),
    }
}

fn main() -> ExitCode {
    let result = parse().and_then(|a| run(&a));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("alp-ml: {e}");
            ExitCode::FAILURE
        }
    }
}
