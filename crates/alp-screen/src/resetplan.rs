// SPDX-License-Identifier: AGPL-3.0-or-later
// crates/alp-screen/src/resetplan.rs
//! Pure logic for the reset flows used by the UI.
//!
//! The reset process has two high‑level variants:
//! * `Disconnect` – “Reset ALP‑OS Settings” (yellow button).  It detaches
//!   the archive, clears network, preferences, phones and messages.
//! * `FullWipe`   – “Delete everything” (red button).  It does all the
//!   above **and** formats every disk after a second confirmation slide.
//!
//! The function `reset_plan` returns a `ResetPlan` that contains the
//! ordered list of confirmation slides and the actions the UI must
//! perform.  All types are `#[derive(Debug, PartialEq, Eq, Clone)]` so
//! they can be compared easily in tests.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// The two kinds of reset the user can request.
pub enum ResetKind {
    /// “Reset ALP‑OS Settings” – detach archive, clear prefs, etc.
    Disconnect,
    /// “Delete everything” – detach archive, clear data **and**
    /// format all disks.
    FullWipe,
}

/// Actions performed by the reset logic.  The order of these actions
/// is significant and must match the UI flow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResetAction {
    /// Detach the archive disk from the system.
    DetachArchive,
    /// Clear stored network configuration.
    ClearNetwork,
    /// Clear stored user preferences.
    ClearPrefs,
    /// Detach and delete all linked phones.
    ClearPhones,
    /// Remove messages and logs, but keep one line "reset done" so the
    /// reset itself stays on record (review S4).
    ClearMessagesKeepResetNote,
    /// Format all disks (only for `FullWipe`).
    FormatAll,
}

/// The user‑facing confirmation steps.  These are rendered as
/// slides in the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmStep {
    /// Explanation slide (first slide for both variants).
    Explanation,
    /// Prompt the user for the ALP‑OS password.
    PasswordPrompt,
    /// Second slide for the `FullWipe` variant – the “last chance”
    /// warning.
    LastChance,
}

/// A complete reset plan consisting of the confirmation steps
/// followed by the list of actions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResetPlan {
    pub confirm_steps: Vec<ConfirmStep>,
    pub actions: Vec<ResetAction>,
}

impl ResetPlan {
    /// The daemon must re-check the ALP-OS Password inside the same request
    /// that resets (never trust only the screen). Always true.
    pub fn needs_password(&self) -> bool {
        self.confirm_steps.contains(&ConfirmStep::PasswordPrompt)
    }

    /// The daemon must also require a short-lived single-use confirm token
    /// for the last-chance step before it formats anything.
    pub fn needs_second_confirm(&self) -> bool {
        self.confirm_steps.contains(&ConfirmStep::LastChance)
    }

    /// True when the plan formats disks (destructive disk rules apply).
    pub fn formats_disks(&self) -> bool {
        self.actions.contains(&ResetAction::FormatAll)
    }
}

/// Build a `ResetPlan` for the given `kind`.
///
/// The returned plan follows the order specified in the spec:
/// 1. Confirmation slides – always `Explanation` then `PasswordPrompt`,
///    with an additional `LastChance` for `FullWipe`.
/// 2. Actions – `DetachArchive` first, then clearing actions,
///    finally `FormatAll` for `FullWipe`.
///
/// The function is pure and has no side effects.
pub fn reset_plan(kind: ResetKind) -> ResetPlan {
    let mut confirm_steps = vec![ConfirmStep::Explanation, ConfirmStep::PasswordPrompt];
    if matches!(kind, ResetKind::FullWipe) {
        confirm_steps.push(ConfirmStep::LastChance);
    }

    let mut actions = vec![
        ResetAction::DetachArchive,
        ResetAction::ClearNetwork,
        ResetAction::ClearPrefs,
        ResetAction::ClearPhones,
        ResetAction::ClearMessagesKeepResetNote,
    ];

    if matches!(kind, ResetKind::FullWipe) {
        actions.push(ResetAction::FormatAll);
    }

    ResetPlan {
        confirm_steps,
        actions,
    }
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default, unused_mut)]
mod tests {
    use super::*;

    #[test]
    fn plan_facts_for_the_daemon() {
        let d = reset_plan(ResetKind::Disconnect);
        assert!(d.needs_password() && !d.needs_second_confirm() && !d.formats_disks());
        let w = reset_plan(ResetKind::FullWipe);
        assert!(w.needs_password() && w.needs_second_confirm() && w.formats_disks());
    }

    #[test]
    fn disconnect_order() {
        let plan = reset_plan(ResetKind::Disconnect);
        // Confirm steps
        assert_eq!(
            plan.confirm_steps,
            vec![ConfirmStep::Explanation, ConfirmStep::PasswordPrompt]
        );
        // Action order
        assert_eq!(
            plan.actions,
            vec![
                ResetAction::DetachArchive,
                ResetAction::ClearNetwork,
                ResetAction::ClearPrefs,
                ResetAction::ClearPhones,
                ResetAction::ClearMessagesKeepResetNote,
            ]
        );
    }

    #[test]
    fn fullwipe_order() {
        let plan = reset_plan(ResetKind::FullWipe);
        // Confirm steps
        assert_eq!(
            plan.confirm_steps,
            vec![
                ConfirmStep::Explanation,
                ConfirmStep::PasswordPrompt,
                ConfirmStep::LastChance
            ]
        );
        // Action order
        assert_eq!(
            plan.actions,
            vec![
                ResetAction::DetachArchive,
                ResetAction::ClearNetwork,
                ResetAction::ClearPrefs,
                ResetAction::ClearPhones,
                ResetAction::ClearMessagesKeepResetNote,
                ResetAction::FormatAll,
            ]
        );
    }

    // ------------------------------------------------------------------
    // Additional explicit checks to improve clarity
    // ------------------------------------------------------------------
    #[test]
    fn disconnect_has_no_last_chance() {
        let plan = reset_plan(ResetKind::Disconnect);
        assert!(!plan.confirm_steps.contains(&ConfirmStep::LastChance));
    }

    #[test]
    fn fullwipe_contains_last_chance_and_format() {
        let plan = reset_plan(ResetKind::FullWipe);
        assert!(plan.confirm_steps.contains(&ConfirmStep::LastChance));
        assert!(plan.actions.contains(&ResetAction::FormatAll));
    }

    #[test]
    fn disconnect_has_no_format_all() {
        let plan = reset_plan(ResetKind::Disconnect);
        assert!(!plan.actions.contains(&ResetAction::FormatAll));
    }

    #[test]
    fn confirm_step_lengths() {
        assert_eq!(reset_plan(ResetKind::Disconnect).confirm_steps.len(), 2);
        assert_eq!(reset_plan(ResetKind::FullWipe).confirm_steps.len(), 3);
    }

    #[test]
    fn action_lengths() {
        assert_eq!(reset_plan(ResetKind::Disconnect).actions.len(), 5);
        assert_eq!(reset_plan(ResetKind::FullWipe).actions.len(), 6);
    }
}
