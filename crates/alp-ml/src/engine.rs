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

struct Model {
    spec: Spec,
    vision: Side<Session>,
    text: Side<(Session, Tokenizer)>,
}

/// The real models.
pub struct Onnx {
    dir: PathBuf,
    threads: usize,
    idle: Duration,
    /// Which models may be served (from `models`); others get 422.
    allowed: Vec<Spec>,
    models: Vec<Model>,
}

impl Onnx {
    /// `dir` holds one sub-directory per model (`Spec::dir`).
    #[must_use]
    pub fn new(dir: PathBuf, threads: usize, idle: Duration, allowed: Vec<Spec>) -> Self {
        Self {
            dir,
            threads: threads.max(1),
            idle,
            allowed,
            models: Vec::new(),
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

fn session(bytes: &[u8], threads: usize) -> Result<Session, EngineError> {
    Session::builder()
        .map_err(internal)?
        .with_optimization_level(GraphOptimizationLevel::Level3)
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
fn pooled(
    s: &mut Session,
    input: Tensor<impl ort::tensor::PrimitiveTensorElementType + std::fmt::Debug + Clone + 'static>,
    dims: usize,
) -> Result<Vec<f32>, EngineError> {
    let out = s
        .run(ort::inputs![input].map_err(internal)?)
        .map_err(internal)?;
    let v = out.get("pooler_output").ok_or_else(|| {
        let names: Vec<&str> = out.keys().collect();
        internal(format!("model has no pooler_output (it has {names:?})"))
    })?;
    let (_, data) = v.try_extract_raw_tensor::<f32>().map_err(internal)?;
    if data.len() != dims {
        return Err(internal(format!(
            "embedding has {} numbers, expected {dims}",
            data.len()
        )));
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
        let m = self.model(model)?;
        let spec = m.spec;
        let input = picture::input(&img, spec.side);
        let tensor =
            Tensor::from_array(([1usize, 3, spec.side, spec.side], input)).map_err(internal)?;
        let s = m
            .vision
            .get(|| session(&Onnx::read(&dir, &spec, &spec.vision)?, threads))?;
        Ok((pooled(s, tensor, spec.dims)?, img.height, img.width))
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
        pooled(s, tensor, spec.dims)
    }

    fn unload_idle(&mut self) {
        for m in &mut self.models {
            m.vision.drop_if_idle(self.idle);
            m.text.drop_if_idle(self.idle);
        }
    }
}
