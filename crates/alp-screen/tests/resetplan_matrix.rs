// crates/alp-screen/tests/resetplan_matrix.rs
//
// Integration tests exercising the public `resetplan` API.
// These tests use the real crate entry point (`alp_screen::resetplan::*`)
// to ensure the exported types and functions behave as documented.

use alp_screen::resetplan::{ConfirmStep, ResetAction, ResetKind, reset_plan};

/// Verify that a `Disconnect` plan contains the correct confirmation
/// steps and actions in the expected order.
#[test]
fn disconnect_plan_is_correct() {
    let plan = reset_plan(ResetKind::Disconnect);
    assert_eq!(
        plan.confirm_steps,
        vec![ConfirmStep::Explanation, ConfirmStep::PasswordPrompt]
    );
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

/// Verify that a `FullWipe` plan contains the extra confirmation step
/// and the `FormatAll` action.
#[test]
fn fullwipe_plan_is_correct() {
    let plan = reset_plan(ResetKind::FullWipe);
    assert_eq!(
        plan.confirm_steps,
        vec![
            ConfirmStep::Explanation,
            ConfirmStep::PasswordPrompt,
            ConfirmStep::LastChance,
        ]
    );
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

/// The `Disconnect` plan must not contain a `LastChance` slide.
#[test]
fn disconnect_has_no_last_chance() {
    let plan = reset_plan(ResetKind::Disconnect);
    assert!(!plan.confirm_steps.contains(&ConfirmStep::LastChance));
}

/// The `FullWipe` plan must contain a `LastChance` slide
/// and a `FormatAll` action.
#[test]
fn fullwipe_has_last_chance_and_format() {
    let plan = reset_plan(ResetKind::FullWipe);
    assert!(plan.confirm_steps.contains(&ConfirmStep::LastChance));
    assert!(plan.actions.contains(&ResetAction::FormatAll));
}

/// The two plans must be distinct.
#[test]
fn plans_are_not_equal() {
    assert_ne!(
        reset_plan(ResetKind::Disconnect),
        reset_plan(ResetKind::FullWipe)
    );
}

/// The order of actions is significant – verify the first and last
/// elements for each kind.
#[test]
fn action_order_is_preserved() {
    let disconnect = reset_plan(ResetKind::Disconnect);
    assert_eq!(
        disconnect.actions.first(),
        Some(&ResetAction::DetachArchive)
    );
    assert_eq!(
        disconnect.actions.last(),
        Some(&ResetAction::ClearMessagesKeepResetNote)
    );

    let fullwipe = reset_plan(ResetKind::FullWipe);
    assert_eq!(fullwipe.actions.first(), Some(&ResetAction::DetachArchive));
    assert_eq!(fullwipe.actions.last(), Some(&ResetAction::FormatAll));
}

/// The number of confirmation steps and actions matches the spec.
#[test]
fn step_and_action_counts_match() {
    assert_eq!(reset_plan(ResetKind::Disconnect).confirm_steps.len(), 2);
    assert_eq!(reset_plan(ResetKind::FullWipe).confirm_steps.len(), 3);
    assert_eq!(reset_plan(ResetKind::Disconnect).actions.len(), 5);
    assert_eq!(reset_plan(ResetKind::FullWipe).actions.len(), 6);
}
