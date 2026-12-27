// SPDX-License-Identifier: AGPL-3.0-or-later
//! Wrapping a short search in a sentence like the captions the model saw
//! ("a photo of a dog"), which can make a one-word search less ambiguous:
//! in some languages one word for "mountains" also means "lifted".
//!
//! Every search goes through it ([`crate::search`]; measured, ADR 0084). Only
//! the text sent to the model changes; nothing is stored or written to a log.

/// Searches longer than this many words are left as they are.
pub const MAX_WORDS: usize = 4;

/// Is `text` in the right-to-left script that has a known sentence below?
#[must_use]
pub fn rtl_known(text: &str) -> bool {
    text.chars().any(|c| ('\u{0590}'..='\u{05FF}').contains(&c))
}

/// The sentence for `text`, or `text` itself when it is long, already a
/// sentence, or in a script without a known sentence.
#[must_use]
pub fn wrap(text: &str) -> String {
    let t = text.trim();
    let words = t.split_whitespace().take(MAX_WORDS + 1).count();
    if words == 0 || words > MAX_WORDS {
        return text.to_string();
    }
    if rtl_known(t) {
        if t.starts_with("תמונה") {
            return text.to_string();
        }
        return format!("תמונה של {t}");
    }
    if t.is_ascii() {
        let low = t.to_ascii_lowercase();
        let begins = |with: &str| {
            low.strip_prefix(with)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
        };
        if begins("a photo") || begins("photo of") || begins("picture of") {
            return text.to_string();
        }
        return format!("a photo of {t}");
    }
    text.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_searches_become_captions() {
        assert_eq!(wrap("dog"), "a photo of dog");
        assert_eq!(wrap("a photographer"), "a photo of a photographer");
        assert_eq!(wrap("a photo"), "a photo");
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
}
