// SPDX-License-Identifier: AGPL-3.0-or-later
//! SigLIP2 on ONNX Runtime (feature `onnx`).
//!
//! The runtime is the face crate's: Debian trixie's `libonnxruntime1.21`,
//! opened at run time. Each file is checked against its pinned size and
//! SHA-256 and loaded from memory, so a file swapped after the check is
//! never used.
//!
//! Models load on first use and are dropped after [`Engine::unload_idle`]
//! finds them unused for the idle time, so a box that is not indexing
//! keeps the memory free. The picture side and the text side load
//! separately: a search needs only the text side.
//!
//! With a graphics card ([`Onnx::with_card`], ADR 0060) the picture side
//! runs there, from its own file. A card that stops answering is given up:
//! the processor goes on with the photos, and [`crate::card::Status`] says
//! so.

use crate::card::{self, Status};
use crate::models::Spec;
use crate::picture;
use crate::protocol::{Engine, EngineError};
use crate::tokenizer::{self, Tokenizer};
use alp_faces::model::ModelInfo;
use alp_faces::onnx::read_checked;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn internal(e: impl std::fmt::Display) -> EngineError {
    EngineError::Internal(e.to_string())
}

struct Side<T> {
    loaded: Option<(T, Instant)>,
}

impl<T> Side<T> {
    const fn empty() -> Self {
        Self { loaded: None }
    }

    fn get(
        &mut self,
        load: impl FnOnce() -> Result<T, EngineError>,
    ) -> Result<&mut T, EngineError> {
        if self.loaded.is_none() {
            self.loaded = Some((load()?, Instant::now()));
        }
        let (v, at) = self
            .loaded
            .as_mut()
            .ok_or_else(|| internal("model not loaded"))?;
        *at = Instant::now();
        Ok(v)
    }

    /// Used until now: the idle time starts when the work ends.
    fn used(&mut self) {
        if let Some((_, at)) = self.loaded.as_mut() {
            *at = Instant::now();
        }
    }

    fn drop_if_idle(&mut self, idle: Duration) {
        if self
            .loaded
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() >= idle)
        {
            self.loaded = None;
        }
    }
}

/// The graphics card (ADR 0060).
struct Card {
    /// Holds one sub-directory per model, like the processor's `dir`.
    dir: PathBuf,
    /// Tells alpd where photos are looked at.
    status: Option<PathBuf>,
    /// Why the card is not used any more (until the server starts again).
    gave_up: Option<String>,
    watch: card::Watch,
}

struct Model {
    spec: Spec,
    /// The picture side on the graphics card.
    on_card: Side<Session>,
    vision: Side<Session>,
    text: Side<(Session, Tokenizer)>,
}

/// The real models.
pub struct Onnx {
    dir: PathBuf,
    threads: usize,
    idle: Duration,
    /// The text side stays: a person waits for it, and it takes seconds to load.
    keep_text: bool,
    /// Which models may be served (from `models`); others get 422.
    allowed: Vec<Spec>,
    models: Vec<Model>,
    card: Option<Card>,
}

impl Onnx {
    /// `dir` holds one sub-directory per model (`Spec::dir`).
    #[must_use]
    pub fn new(dir: PathBuf, threads: usize, idle: Duration, allowed: Vec<Spec>) -> Self {
        Self {
            dir,
            threads: threads.max(1),
            idle,
            keep_text: false,
            allowed,
            models: Vec::new(),
            card: None,
        }
    }

    pub fn keep_text(&mut self, keep: bool) {
        self.keep_text = keep;
    }

    /// Looks at photos on the graphics card. `dir` holds the card's own
    /// model files, `status` is where [`Status`] is written. Returns the
    /// watch that tells how long the card has been at work.
    pub fn with_card(&mut self, dir: PathBuf, status: Option<PathBuf>) -> card::Watch {
        let watch = card::Watch::default();
        self.card = Some(Card {
            dir,
            status,
            gave_up: None,
            watch: watch.clone(),
        });
        watch
    }

    /// The picture's numbers from the graphics card, or `None` when there
    /// is no card (any more). A card that fails twice in a row, the second
    /// time with the model loaded again, is given up.
    fn on_the_card(&mut self, spec: &Spec, input: &[f32]) -> Option<Vec<f32>> {
        let threads = self.threads;
        if self.card.as_ref().is_none_or(|c| c.gave_up.is_some()) {
            return None;
        }
        let mut why = String::new();
        for _ in 0..2 {
            let dir = self.card.as_ref()?.dir.clone();
            let watch = self.card.as_ref()?.watch.clone();
            let m = self.model(spec.immich_name).ok()?;
            // Read before the watch begins: a slow disk is no card that hangs.
            let file = match m.on_card.loaded {
                Some(_) => Ok(Vec::new()),
                None => Onnx::read(&dir, spec, &spec.card),
            };
            let at_work = watch.begin();
            let r = file
                .and_then(|f| m.on_card.get(|| card_session(&f, threads)))
                .and_then(|s| {
                    let t = Tensor::from_array(([1usize, 3, spec.side, spec.side], input.to_vec()))
                        .map_err(internal)?;
                    pooled(s, t, spec.dims)
                });
            drop(at_work);
            match r {
                Ok(v) => {
                    m.on_card.used();
                    self.say(&Status::Card);
                    return Some(v);
                }
                Err(e) => {
                    m.on_card.loaded = None;
                    why = format!("{e:?}");
                }
            }
        }
        eprintln!("alp-ml: the graphics card is not used any more: {why}");
        self.say(&Status::Processor(why.clone()));
        if let Some(c) = self.card.as_mut() {
            c.gave_up = Some(why);
        }
        None
    }

    fn say(&self, s: &Status) {
        if let Some(p) = self.card.as_ref().and_then(|c| c.status.as_ref()) {
            s.write(p);
        }
    }

    fn model(&mut self, name: &str) -> Result<&mut Model, EngineError> {
        let spec = *self
            .allowed
            .iter()
            .find(|s| s.immich_name == name)
            .ok_or_else(|| EngineError::UnknownModel(name.to_string()))?;
        let at = match self.models.iter().position(|m| m.spec.immich_name == name) {
            Some(i) => i,
            None => {
                self.models.push(Model {
                    spec,
                    on_card: Side::empty(),
                    vision: Side::empty(),
                    text: Side::empty(),
                });
                self.models.len() - 1
            }
        };
        Ok(&mut self.models[at])
    }

    fn read(dir: &std::path::Path, spec: &Spec, info: &ModelInfo) -> Result<Vec<u8>, EngineError> {
        read_checked(&dir.join(spec.dir).join(info.file), info)
            .map_err(|e| EngineError::Internal(e.0))
    }
}

pub(crate) fn session(bytes: &[u8], threads: usize) -> Result<Session, EngineError> {
    Session::builder()
        .map_err(internal)?
        .with_optimization_level(GraphOptimizationLevel::All)
        .map_err(internal)?
        .with_intra_threads(threads)
        .map_err(internal)?
        .with_inter_threads(1)
        .map_err(internal)?
        .commit_from_memory(bytes)
        .map_err(internal)
}

/// A session on the graphics card: ONNX Runtime's WebGPU backend over
/// Vulkan. An error when Vulkan shows no card; what the backend cannot do
/// itself runs on the processor (with these models, only shape sums).
pub(crate) fn card_session(bytes: &[u8], threads: usize) -> Result<Session, EngineError> {
    use ort::ep::webgpu::{DawnBackendType, ValidationMode, WebGPU};
    let card = WebGPU::default()
        .with_dawn_backend_type(DawnBackendType::Vulkan)
        .with_validation_mode(ValidationMode::Disabled)
        .build()
        .error_on_failure();
    Session::builder()
        .map_err(internal)?
        .with_execution_providers([card])
        .map_err(internal)?
        .with_optimization_level(GraphOptimizationLevel::All)
        .map_err(internal)?
        .with_intra_threads(threads)
        .map_err(internal)?
        .with_inter_threads(1)
        .map_err(internal)?
        .commit_from_memory(bytes)
        .map_err(internal)
}

/// Runs `s` on one input and returns its `pooler_output`, scaled to
/// length 1, after checking its size.
pub(crate) fn pooled(
    s: &mut Session,
    input: Tensor<impl ort::value::PrimitiveTensorElementType + std::fmt::Debug + Clone + 'static>,
    dims: usize,
) -> Result<Vec<f32>, EngineError> {
    let out = s.run(ort::inputs![input]).map_err(internal)?;
    let v = out.get("pooler_output").ok_or_else(|| {
        let names: Vec<&str> = out.keys().collect();
        internal(format!("model has no pooler_output (it has {names:?})"))
    })?;
    let (_, data) = v.try_extract_tensor::<f32>().map_err(internal)?;
    if data.len() != dims {
        return Err(internal(format!(
            "embedding has {} numbers, expected {dims}",
            data.len()
        )));
    }
    if !data.iter().all(|x| x.is_finite()) {
        return Err(internal("the model gave numbers that are not finite"));
    }
    let mut e = data.to_vec();
    picture::normalise(&mut e);
    Ok(e)
}

impl Engine for Onnx {
    fn image(
        &mut self,
        model: &str,
        bytes: &[u8],
    ) -> Result<(Vec<f32>, usize, usize), EngineError> {
        picture::check_jpeg(bytes).map_err(EngineError::BadInput)?;
        let img = alp_faces::image::decode_jpeg(bytes).map_err(EngineError::BadInput)?;
        let (dir, threads) = (self.dir.clone(), self.threads);
        let spec = self.model(model)?.spec;
        let input = picture::input(&img, spec.side);
        if let Some(v) = self.on_the_card(&spec, &input) {
            return Ok((v, img.height, img.width));
        }
        let m = self.model(model)?;
        let tensor =
            Tensor::from_array(([1usize, 3, spec.side, spec.side], input)).map_err(internal)?;
        let s = m
            .vision
            .get(|| session(&Onnx::read(&dir, &spec, &spec.vision)?, threads))?;
        let v = pooled(s, tensor, spec.dims);
        m.vision.used();
        Ok((v?, img.height, img.width))
    }

    fn text(&mut self, model: &str, text: &str) -> Result<Vec<f32>, EngineError> {
        let (dir, threads) = (self.dir.clone(), self.threads);
        let m = self.model(model)?;
        let spec = m.spec;
        let (s, tok) = m.text.get(|| {
            let tok = Tokenizer::from_json(&Onnx::read(&dir, &spec, &spec.tokenizer)?)
                .map_err(internal)?;
            Ok((
                session(&Onnx::read(&dir, &spec, &spec.text)?, threads)?,
                tok,
            ))
        })?;
        let ids = tok.encode(text, &tokenizer::SIGLIP2);
        let tensor = Tensor::from_array(([1usize, ids.len()], ids)).map_err(internal)?;
        let v = pooled(s, tensor, spec.dims);
        m.text.used();
        v
    }

    fn unload_idle(&mut self) {
        for m in &mut self.models {
            m.on_card.drop_if_idle(self.idle);
            m.vision.drop_if_idle(self.idle);
            if !self.keep_text {
                m.text.drop_if_idle(self.idle);
            }
        }
    }
}
