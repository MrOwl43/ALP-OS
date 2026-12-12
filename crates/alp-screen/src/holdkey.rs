// SPDX-License-Identifier: AGPL-3.0-or-later
//! Hold-Enter alternative to the slide (review U6, diagram 3): holding
//! Enter or Space for [`HOLD_MS`] fills the slide; letting go early empties
//! it again. Pure model here; the GTK glue is `style::hold_to_confirm`.

/// How long the key must be held.
pub const HOLD_MS: u64 = 2000;

/// Slide value 0..=100 after the key was held `held_ms` milliseconds.
pub fn value_after(held_ms: u64) -> f64 {
    (held_ms.min(HOLD_MS) as f64) * 100.0 / HOLD_MS as f64
}

/// True once the hold is long enough to count as the confirmation.
pub fn confirmed(held_ms: u64) -> bool {
    held_ms >= HOLD_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_in_two_seconds() {
        assert_eq!(value_after(0), 0.0);
        assert_eq!(value_after(1000), 50.0);
        assert_eq!(value_after(2000), 100.0);
        assert_eq!(value_after(9000), 100.0);
    }

    #[test]
    fn only_a_full_hold_confirms() {
        assert!(!confirmed(1999));
        assert!(confirmed(2000));
    }
}
