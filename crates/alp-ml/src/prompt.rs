// SPDX-License-Identifier: AGPL-3.0-or-later
//! Wrapping a short search in a sentence like the captions the model saw
//! ("a photo of a dog"), which can make a one-word search less ambiguous:
//! in some languages one word for "mountains" also means "lifted".
//!
//! Off unless `alp-ml serve --photo-prompt` is given; whether it helps is
//! measured by `tools/ml/search-check.py` (ADR 0056). Only the text sent to
//! the model changes; nothing is stored or written to a log.

use crate::protocol::{Engine, EngineError};

/// Searches longer than this many words are left as they are.
pub const MAX_WORDS: usize = 4;

/// A right-to-left script that has a known sentence below.
fn rtl_known(c: char) -> bool {
    ('\u{0590}'..='\u{05FF}').contains(&c)
}

/// The sentence for `text`, or `text` itself when it is long, already a
/// sentence, or in a script without a known sentence.
#[must_use]
pub fn wrap(text: &str) -> String {
    let t = text.trim();
    let words = t.split_whitespace().count();
    if words == 0 || words > MAX_WORDS {
        return text.to_string();
    }
    if t.chars().any(rtl_known) {
        if t.starts_with("תמונה") {
            return text.to_string();
        }
        return format!("תמונה של {t}");
    }
    if t.is_ascii() {
        let low = t.to_ascii_lowercase();
        if low.starts_with("a photo")
            || low.starts_with("photo of")
            || low.starts_with("picture of")
        {
            return text.to_string();
        }
        return format!("a photo of {t}");
    }
    text.to_string()
}

/// An engine that wraps every search text with [`wrap`] first.
pub struct Prompted<E>(pub E);

impl<E: Engine> Engine for Prompted<E> {
    fn image(
        &mut self,
        model: &str,
        bytes: &[u8],
    ) -> Result<(Vec<f32>, usize, usize), EngineError> {
        self.0.image(model, bytes)
    }
    fn text(&mut self, model: &str, text: &str) -> Result<Vec<f32>, EngineError> {
        self.0.text(model, &wrap(text))
    }
    fn unload_idle(&mut self) {
        self.0.unload_idle();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_searches_become_captions() {
        assert_eq!(wrap("dog"), "a photo of dog");
        assert_eq!(wrap(" red car "), "a photo of red car");
        assert_eq!(wrap("הרים"), "תמונה של הרים");
        assert_eq!(wrap("הכלב שלי בחוף"), "תמונה של הכלב שלי בחוף");
    }

    #[test]
    fn long_or_ready_searches_stay() {
        assert_eq!(
            wrap("my dog running on the beach"),
            "my dog running on the beach"
        );
        assert_eq!(wrap("A photo of a cat"), "A photo of a cat");
        assert_eq!(wrap("תמונה של חתול"), "תמונה של חתול");
        assert_eq!(wrap("Straße"), "Straße");
        assert_eq!(wrap("   "), "   ");
    }

    #[test]
    fn the_engine_sees_the_caption() {
        struct Echo(String);
        impl Engine for Echo {
            fn image(
                &mut self,
                _: &str,
                _: &[u8],
            ) -> Result<(Vec<f32>, usize, usize), EngineError> {
                Ok((vec![], 0, 0))
            }
            fn text(&mut self, _: &str, t: &str) -> Result<Vec<f32>, EngineError> {
                self.0 = t.to_string();
                Ok(vec![1.0])
            }
        }
        let mut p = Prompted(Echo(String::new()));
        p.text("m", "שלג").unwrap();
        assert_eq!(p.0.0, "תמונה של שלג");
    }
}
