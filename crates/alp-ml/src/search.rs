// SPDX-License-Identifier: AGPL-3.0-or-later
//! What was typed, as numbers that also say where a search ends (ADR 0084).
//!
//! The photo service orders all photos by how near they are and returns them
//! all: a search for something that is in no photo showed the whole gallery,
//! and the same few photos were near everything. Two steps change that:
//!
//! - **What every search has in common is taken away**: the average of a few
//!   ordinary searches ([`ORDINARY`]). A photo that is near all of them is no
//!   answer to any.
//! - **The length of the numbers says how near is near enough**: they are
//!   divided by the model's [`Spec::fits`], so a photo fits when its product
//!   with them is 1 or more. The photo service's own order looks at the
//!   direction only and is not changed by it; `alp-search-cut.mjs` in the
//!   photo service leaves out what does not fit.

use crate::models::Spec;
use crate::prompt;
use crate::protocol::{Engine, EngineError};

/// Ordinary searches of many kinds, measured with `tools/ml/search-cut.py`.
const ORDINARY: [&str; 12] = [
    "dog",
    "car",
    "food",
    "people",
    "document",
    "boat",
    "baby",
    "tree",
    "kitchen",
    "city at night",
    "screenshot",
    "football",
];

/// An engine for searches: pictures as they are, words as above.
pub struct Search<E> {
    engine: E,
    spec: Spec,
    /// The average of [`ORDINARY`], worked out with the first search and kept.
    common: Option<Vec<f32>>,
}

impl<E: Engine> Search<E> {
    pub fn new(engine: E, spec: Spec) -> Self {
        Self {
            engine,
            spec,
            common: None,
        }
    }

    fn common(&mut self, model: &str) -> Result<Vec<f32>, EngineError> {
        if let Some(c) = &self.common {
            return Ok(c.clone());
        }
        let mut sum = vec![0.0f32; self.spec.dims];
        for s in ORDINARY {
            let v = self.engine.text(model, &prompt::wrap(s))?;
            for (a, b) in sum.iter_mut().zip(&v) {
                *a += b / ORDINARY.len() as f32;
            }
        }
        self.common = Some(sum.clone());
        Ok(sum)
    }
}

impl<E: Engine> Engine for Search<E> {
    fn image(
        &mut self,
        model: &str,
        bytes: &[u8],
    ) -> Result<(Vec<f32>, usize, usize), EngineError> {
        self.engine.image(model, bytes)
    }

    fn text(&mut self, model: &str, text: &str) -> Result<Vec<f32>, EngineError> {
        // First: an unknown model is told as such.
        let mut v = self.engine.text(model, &prompt::wrap(text))?;
        let common = self.common(model)?;
        for (a, b) in v.iter_mut().zip(&common) {
            *a = (*a - b) / self.spec.fits;
        }
        Ok(v)
    }

    fn unload_idle(&mut self) {
        self.engine.unload_idle();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::SMALL;

    /// Every search leans the same way (number 0); "dog" also to number 1.
    struct Fake(usize);
    impl Engine for Fake {
        fn image(&mut self, _: &str, _: &[u8]) -> Result<(Vec<f32>, usize, usize), EngineError> {
            Ok((vec![1.0, 0.0], 1, 1))
        }
        fn text(&mut self, _: &str, text: &str) -> Result<Vec<f32>, EngineError> {
            self.0 += 1;
            assert!(text.starts_with("a photo of "), "{text}");
            Ok(if text.ends_with("dog") {
                vec![0.6, 0.8]
            } else {
                vec![1.0, 0.0]
            })
        }
        fn unload_idle(&mut self) {}
    }

    #[test]
    fn what_all_searches_share_is_no_answer() {
        let spec = Spec { dims: 2, ..SMALL };
        let mut s = Search::new(Fake(0), spec);
        let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>();
        let near_all = [1.0, 0.0];
        let dog = [0.6, 0.8];
        let v = s.text("m", "dog").unwrap();
        assert!(dot(&v, &dog) >= 1.0, "{v:?}");
        assert!(dot(&v, &near_all) < 1.0, "{v:?}");
        // Nothing there: near to nothing.
        let v = s.text("m", "elephant").unwrap();
        assert!(dot(&v, &dog) < 1.0, "{v:?}");
        // The average is worked out once.
        assert_eq!(s.engine.0, 2 + ORDINARY.len());
        assert_eq!(s.image("m", b"").unwrap().0, [1.0, 0.0]);
    }
}
