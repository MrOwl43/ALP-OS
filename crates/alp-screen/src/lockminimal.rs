// SPDX-License-Identifier: AGPL-3.0-or-later
//! # Minimal Lock‑Screen Model
//!
//! A *pure* data‑only model that represents the state of a minimal lock screen.
//! It contains:
//!   * `is_locked` – whether the screen is locked
//!   * `clock` – a human‑readable string shown in the status bar
//!   * `status_line` – arbitrary status text (e.g. “Locked”, “Unlocked”, …)
//!   * `power_button_pressed` – a flag that is set when the power button is pressed
//!
//! No UI code or external dependencies are used – the struct can be unit‑tested
//! entirely in isolation.

use std::fmt;

/// The minimal lock‑screen model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LockScreenModel {
    /// Whether the screen is currently locked.
    pub is_locked: bool,
    /// Clock string to display (e.g. “12:34 PM”).
    pub clock: String,
    /// Status line (e.g. “Locked”, “Ready”, etc.).
    pub status_line: String,
    /// Flag set to `true` as soon as the power button is pressed.
    pub power_button_pressed: bool,
}

impl LockScreenModel {
    /// Create a new, unlocked model with empty strings.
    #[inline]
    pub fn new() -> Self {
        Self {
            is_locked: false,
            clock: String::new(),
            status_line: String::new(),
            power_button_pressed: false,
        }
    }

    /// Simulate pressing the power button.
    ///
    /// The flag `power_button_pressed` is set to `true`.  The lock state
    /// is toggled – pressing the button unlocks a locked screen and vice‑versa.
    /// The flag is **not** cleared automatically; call `reset_power_button()` to do so.
    #[inline]
    pub fn press_power_button(&mut self) {
        self.power_button_pressed = true;
        self.is_locked = !self.is_locked;
        // Update the status line to reflect the new state.
        self.status_line = if self.is_locked {
            "Locked".to_string()
        } else {
            "Unlocked".to_string()
        };
    }

    /// Clear the `power_button_pressed` flag.
    #[inline]
    pub fn reset_power_button(&mut self) {
        self.power_button_pressed = false;
    }

    /// Set the clock string.
    #[inline]
    pub fn update_clock(&mut self, new_clock: &str) {
        self.clock = new_clock.to_string();
    }

    /// Set an arbitrary status line.
    #[inline]
    pub fn set_status_line(&mut self, new_status: &str) {
        self.status_line = new_status.to_string();
    }
}

/// Pretty printing for debugging purposes.
impl fmt::Display for LockScreenModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "LockScreenModel {{ is_locked: {}, clock: \"{}\", status_line: \"{}\", power_button_pressed: {} }}",
            self.is_locked, self.clock, self.status_line, self.power_button_pressed
        )
    }
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default, unused_mut)]
mod tests {
    use super::*;

    #[test]
    fn test_initial_state() {
        let model = LockScreenModel::new();
        assert!(!model.is_locked);
        assert_eq!(model.clock, "");
        assert_eq!(model.status_line, "");
        assert!(!model.power_button_pressed);
    }

    #[test]
    fn test_press_power_button() {
        let mut model = LockScreenModel::new();

        // First press → locked
        model.press_power_button();
        assert!(model.is_locked);
        assert!(model.power_button_pressed);
        assert_eq!(model.status_line, "Locked");

        // Reset flag
        model.reset_power_button();
        assert!(!model.power_button_pressed);

        // Second press → unlocked
        model.press_power_button();
        assert!(!model.is_locked);
        assert!(model.power_button_pressed);
        assert_eq!(model.status_line, "Unlocked");
    }

    #[test]
    fn test_update_clock() {
        let mut model = LockScreenModel::new();
        model.update_clock("12:34 PM");
        assert_eq!(model.clock, "12:34 PM");
    }

    #[test]
    fn test_set_status_line() {
        let mut model = LockScreenModel::new();
        model.set_status_line("Battery low");
        assert_eq!(model.status_line, "Battery low");
    }

    #[test]
    fn test_power_button_flag_behavior() {
        let mut model = LockScreenModel::new();

        // Press button, flag should be true
        model.press_power_button();
        assert!(model.power_button_pressed);

        // Reset flag manually
        model.reset_power_button();
        assert!(!model.power_button_pressed);

        // Ensure pressing again sets flag again
        model.press_power_button();
        assert!(model.power_button_pressed);
    }
}
