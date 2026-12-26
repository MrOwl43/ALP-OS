// SPDX-License-Identifier: AGPL-3.0-or-later
//! Hold-Enter alternative to the slide (review U6, diagram 3): holding
//! Enter or Space for [`HOLD_MS`] fills the slide; letting go early empties
//! it again. Pure model here; the GTK glue is `style::hold_to_confirm`.

/// How long the key must be held.
pub const HOLD_MS: u64 = 5000;

/// Slide value 0..=100 after the key was held `held_ms` milliseconds.
pub fn value_after(held_ms: u64) -> f64 {
    (held_ms.min(HOLD_MS) as f64) * 100.0 / HOLD_MS as f64
}

/// True once the hold is long enough to count as the confirmation.
pub fn confirmed(held_ms: u64) -> bool {
    held_ms >= HOLD_MS
}

/// The keys that are down now. A key that stays down repeats: only its
/// first press is a new one, and only a new press may start a confirmation.
#[derive(Debug, Default)]
pub struct Down {
    keys: Vec<u32>,
    fresh: bool,
}

impl Down {
    pub fn press(&mut self, code: u32) {
        self.fresh = !self.keys.contains(&code);
        if self.fresh {
            self.keys.push(code);
        }
    }

    pub fn release(&mut self, code: u32) {
        self.keys.retain(|k| *k != code);
        self.fresh = false;
    }

    /// Whether the last press was a new one.
    pub fn fresh(&self) -> bool {
        self.fresh
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_that_was_never_let_go_is_not_a_new_press() {
        let mut d = Down::default();
        assert!(!d.fresh());
        d.press(36);
        assert!(d.fresh());
        // Its repeats, on whatever page is open by then.
        d.press(36);
        assert!(!d.fresh());
        // Another key does not make the first one new again.
        d.press(65);
        assert!(d.fresh());
        d.press(36);
        assert!(!d.fresh());
        d.release(36);
        assert!(!d.fresh());
        d.press(36);
        assert!(d.fresh());
    }

    #[test]
    fn fills_in_five_seconds() {
        assert_eq!(value_after(0), 0.0);
        assert_eq!(value_after(2500), 50.0);
        assert_eq!(value_after(5000), 100.0);
        assert_eq!(value_after(9000), 100.0);
    }

    #[test]
    fn only_a_full_hold_confirms() {
        assert!(!confirmed(4999));
        assert!(confirmed(5000));
    }
}
