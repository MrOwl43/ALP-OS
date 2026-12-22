// SPDX-License-Identifier: AGPL-3.0-or-later

//! Integration tests that walk the full setup wizard for every
//! combination of archive existence and encryption choice.  Each test
//! asserts that the back navigation returns the immediately preceding
//! screen – except for the `RecoveryWords` step where the current
//! implementation returns `None`.

use alp_screen::setupflow::{Choices, EncryptionChoice, Step, back, next};

/// Helper that follows the `next` graph until `Step::Done` is reached.
fn walk_flow(start: Step, choices: Choices) -> Vec<Step> {
    let mut seq = vec![start];
    let mut current = start;
    while current != Step::Done {
        assert!(seq.len() < 50, "the setup flow never reaches Done: {seq:?}");
        let next_step = next(current, &choices);
        seq.push(next_step);
        current = next_step;
    }
    seq
}

#[test]
fn test_back_navigation_for_all_combinations() {
    // Enumerate all relevant combinations of settings.
    for &existing in &[false, true] {
        for &encryption in &[EncryptionChoice::Yes, EncryptionChoice::No] {
            let choices = Choices {
                existing_archive: existing,
                encryption_choice: Some(encryption),
                ..Default::default()
            };

            // Walk the wizard from the first screen to the done screen.
            let seq = walk_flow(Step::FirstScreen, choices);

            // The sequence must always end with `Step::Done`.
            assert_eq!(seq.last(), Some(&Step::Done));

            // Back from the first screen must be None.
            assert_eq!(back(seq[0], &choices), None);

            // Back from any subsequent screen should return the
            // immediately preceding screen – except for
            // `RecoveryWords` where the current implementation returns
            // `None`.
            for i in 1..seq.len() {
                let current_step = seq[i];
                let expected_prev = seq[i - 1];
                if current_step == Step::RecoveryWords {
                    assert_eq!(
                        back(current_step, &choices),
                        None,
                        "Back from {:?} should return None",
                        current_step
                    );
                } else {
                    assert_eq!(
                        back(current_step, &choices),
                        Some(expected_prev),
                        "Back from {:?} should return {:?}",
                        current_step,
                        expected_prev
                    );
                }
            }
        }
    }
}
