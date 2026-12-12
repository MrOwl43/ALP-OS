//! Pure logic for a “slide‑alt” confirmation gesture.
//!
//! The gesture is triggered by holding the **Enter** key for a
//! configurable amount of time.  When the key is pressed it starts a
//! timer; the progress is the fraction of the hold time relative to
//! the required duration.  If the key is released before the
//! threshold is reached the gesture is cancelled and the timer is
//! reset.  Releasing the key after the threshold confirms the
//! gesture.  The logic tolerates key‑repeat events – a second
//! “press” while the key is already held does not reset the timer.
//!
//! The module is intentionally free of any `std::time::Instant`
//! dependency; all time information is supplied as an injected
//! `u64` timestamp in milliseconds.  This makes it trivial to unit
//! test the behaviour with deterministic values.

/// The number of milliseconds required to confirm the gesture.
pub const CONFIRM_MS: u64 = 2_000;

/// Holds the state of a slide‑alt gesture.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SlideAlt {
    /// Whether the key is currently considered pressed.
    pressed: bool,
    /// The timestamp (in milliseconds) when the key was first pressed.
    start_time: Option<u64>,
}

impl SlideAlt {
    /// Creates a new, empty gesture.
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Handles a key‑down event at the given timestamp.
    ///
    /// If the key is already pressed, the event is ignored – this
    /// models key‑repeat behaviour.
    #[inline]
    pub fn press(&mut self, time_ms: u64) {
        if !self.pressed {
            self.pressed = true;
            self.start_time = Some(time_ms);
        }
    }

    /// Handles a key‑up event at the given timestamp.
    ///
    /// Returns `true` if the gesture was successfully completed
    /// (i.e. the key had been held for at least `CONFIRM_MS`).
    #[inline]
    pub fn release(&mut self, time_ms: u64) -> bool {
        if self.pressed {
            let elapsed = time_ms.saturating_sub(self.start_time.unwrap_or(time_ms));
            self.pressed = false;
            self.start_time = None;
            elapsed >= CONFIRM_MS
        } else {
            false
        }
    }

    /// Returns the progress fraction (clamped to `[0.0, 1.0]`) at
    /// the given timestamp.
    #[inline]
    pub fn progress(&self, time_ms: u64) -> f64 {
        if self.pressed {
            let elapsed = time_ms.saturating_sub(self.start_time.unwrap_or(time_ms));
            (elapsed as f64 / CONFIRM_MS as f64).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Whether the key is currently pressed.
    #[inline]
    pub fn is_pressed(&self) -> bool {
        self.pressed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_confirm_hold_two_seconds() {
        let mut slide = SlideAlt::new();
        slide.press(0);
        assert!((slide.progress(1000) - 0.5).abs() < 1e-6);
        assert!((slide.progress(2000) - 1.0).abs() < 1e-6);
        assert!(slide.release(2000));
    }

    #[test]
    fn test_early_release_resets() {
        let mut slide = SlideAlt::new();
        slide.press(0);
        assert!(!slide.release(1000));
    }

    #[test]
    fn test_key_repeat_tolerated() {
        let mut slide = SlideAlt::new();
        slide.press(0); // initial press
        slide.press(200); // key‑repeat, should be ignored
        slide.press(400); // another repeat
        assert!((slide.progress(1500) - 0.75).abs() < 1e-6);
    }

    #[test]
    fn test_progress_clamped() {
        let mut slide = SlideAlt::new();
        slide.press(0);
        assert!((slide.progress(3000) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn test_multiple_cycles() {
        let mut slide = SlideAlt::new();
        // First cycle: confirm
        slide.press(0);
        assert!(slide.release(2500));
        // Second cycle: cancel
        slide.press(3000);
        assert!(!slide.release(3500));
        // Third cycle: confirm again
        slide.press(4000);
        assert!(slide.release(6000));
    }
}
