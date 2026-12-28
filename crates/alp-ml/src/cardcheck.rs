// SPDX-License-Identifier: AGPL-3.0-or-later
//! `alp-ml card-check` (ADR 0060): can this graphics card look at photos?
//!
//! The real model runs on a made-up picture, on the card and on the
//! processor. The card is used only when both give the same numbers and
//! the card is faster than the processor with its own, smaller file. No
//! photo is needed or read.

use crate::card::Check;
use crate::engine::{card_session, pooled, session};
use crate::models::Spec;
use crate::protocol::EngineError;
use alp_faces::model::ModelInfo;
use alp_faces::onnx::read_checked;
use ort::session::Session;
use ort::value::Tensor;
use std::path::Path;
use std::time::{Duration, Instant};

/// Runs after the first (which also prepares the card's programs).
const RUNS: usize = 3;

/// A picture with edges, slopes and all colours: channels first, -1 to 1.
#[must_use]
pub fn made_up_picture(side: usize) -> Vec<f32> {
    let mut v = Vec::with_capacity(3 * side * side);
    for c in 0..3 {
        for y in 0..side {
            for x in 0..side {
                let slope = (x * (c + 1) + y * (3 - c)) % (2 * side);
                let block = if (x / 16 + y / 16) % 2 == 0 { 0.5 } else { 1.0 };
                v.push((slope as f32 / side as f32 - 1.0) * block);
            }
        }
    }
    v
}

fn words(e: &EngineError) -> String {
    match e {
        EngineError::UnknownModel(m) | EngineError::BadInput(m) | EngineError::Internal(m) => {
            m.clone()
        }
    }
}

/// One answer.
fn once(s: &mut Session, spec: &Spec, input: &[f32]) -> Result<Vec<f32>, EngineError> {
    let t = Tensor::from_array(([1usize, 3, spec.side, spec.side], input.to_vec()))
        .map_err(|e| EngineError::Internal(e.to_string()))?;
    pooled(s, t, spec.dims)
}

/// One answer and the best time of [`RUNS`] runs after a first one.
fn timed(s: &mut Session, spec: &Spec, input: &[f32]) -> Result<(Vec<f32>, Duration), EngineError> {
    let mut out = once(s, spec, input)?;
    let mut best = Duration::MAX;
    for _ in 0..RUNS {
        let t = Instant::now();
        out = once(s, spec, input)?;
        best = best.min(t.elapsed());
    }
    Ok((out, best))
}

/// `models` holds the processor's files, `card` the card's.
#[must_use]
pub fn check(models: &Path, card: &Path, spec: &Spec, threads: usize) -> Check {
    let read =
        |dir: &Path, info: &ModelInfo| read_checked(&dir.join(spec.dir).join(info.file), info);
    let half = match read(card, &spec.card) {
        Ok(b) => b,
        Err(e) => return Check::failed("failed", e.0),
    };
    let input = made_up_picture(spec.side);
    let mut on_card = match card_session(&half, threads) {
        Ok(s) => s,
        Err(e) => return Check::failed("no_card", words(&e)),
    };
    let (seen, card_time) = match timed(&mut on_card, spec, &input) {
        Ok(r) => r,
        Err(e) => return Check::failed("failed", words(&e)),
    };
    drop(on_card);
    // The same file on the processor: the right answer.
    let right = session(&half, threads).and_then(|mut s| once(&mut s, spec, &input));
    drop(half);
    let right = match right {
        Ok(r) => r,
        Err(e) => return Check::failed("failed", words(&e)),
    };
    // The processor's own file: the time to beat.
    let own = read(models, &spec.vision)
        .map_err(|e| EngineError::Internal(e.0))
        .and_then(|b| session(&b, threads))
        .and_then(|mut s| timed(&mut s, spec, &input));
    match own {
        Ok((_, own_time)) => {
            let same = seen.iter().zip(&right).map(|(a, b)| a * b).sum();
            Check::judge(same, card_time, own_time)
        }
        Err(e) => Check::failed("failed", words(&e)),
    }
}

#[cfg(test)]
mod tests {
    use super::made_up_picture;

    #[test]
    fn the_picture_has_the_models_range() {
        let v = made_up_picture(224);
        assert_eq!(v.len(), 3 * 224 * 224);
        assert!(v.iter().all(|x| (-1.0..=1.0).contains(x)));
        assert!(v.iter().any(|x| *x > 0.8) && v.iter().any(|x| *x < -0.8));
        assert_ne!(v[..224 * 224], v[224 * 224..2 * 224 * 224]);
    }
}
