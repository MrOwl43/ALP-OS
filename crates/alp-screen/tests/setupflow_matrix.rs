// SPDX-License-Identifier: AGPL-3.0-or-later
//! Integration tests for the setup wizard state machine.
//!
//! The tests exercise every reachable combination of `Step` and the
//! relevant fields of `Choices`.  They also verify that the back‑
//! navigation follows the defined graph and that the recovery‑word
//! screen is only reachable when encryption is enabled.

use alp_screen::setupflow::{Choices, EncryptionChoice, Step, back, next};

/// Walk the wizard from `start` to `Step::Done`, returning the full
/// sequence of visited steps.  This helper is identical to the one in
/// `tests/hardening.rs` – we keep it local so the file is self‑contained.
fn walk_flow(start: Step, choices: Choices) -> Vec<Step> {
    let mut seq = vec![start];
    let mut current = start;
    while current != Step::Done {
        let next_step = next(current, &choices);
        assert!(
            !seq.contains(&next_step),
            "in a circle: {seq:?}, {next_step:?}"
        );
        seq.push(next_step);
        current = next_step;
    }
    seq
}

#[test]
fn test_recovery_words_unreachable_without_encryption() {
    // Two dimensions: existing archive and encryption choice.
    for &existing in &[false, true] {
        for encryption in &[EncryptionChoice::Yes, EncryptionChoice::No] {
            let choices = Choices {
                existing_archive: existing,
                encryption_choice: Some(*encryption),
                ..Default::default()
            };

            let seq = walk_flow(Step::FirstScreen, choices);

            // If an existing archive is present, all password/encryption
            // related steps are skipped.
            if existing {
                assert!(
                    !seq.contains(&Step::Password),
                    "Password should be skipped when archive exists (existing={})",
                    existing
                );
                assert!(
                    !seq.contains(&Step::EncryptQuestion),
                    "EncryptQuestion should be skipped when archive exists (existing={})",
                    existing
                );
                assert!(
                    !seq.contains(&Step::RecoveryWords),
                    "RecoveryWords should be skipped when archive exists (existing={})",
                    existing
                );
                continue;
            }

            // For a new archive the password step is always present.
            assert!(
                seq.contains(&Step::Password),
                "Password must appear for a new archive (existing={})",
                existing
            );

            match encryption {
                EncryptionChoice::Yes => {
                    // With encryption enabled we expect the confirmation
                    // slide followed by the recovery words screen.
                    assert!(
                        seq.contains(&Step::YesConfirmSlide),
                        "YesConfirmSlide must be present when encrypting (existing={})",
                        existing
                    );
                    assert!(
                        seq.contains(&Step::RecoveryWords),
                        "RecoveryWords must be present when encrypting (existing={})",
                        existing
                    );
                    // NoConfirmSlide must not appear.
                    assert!(
                        !seq.contains(&Step::NoConfirmSlide),
                        "NoConfirmSlide must be absent when encrypting (existing={})",
                        existing
                    );
                }
                EncryptionChoice::No => {
                    // When encryption is disabled we get the NoConfirm slide
                    // and no recovery words.
                    assert!(
                        seq.contains(&Step::NoConfirmSlide),
                        "NoConfirmSlide must be present when not encrypting (existing={})",
                        existing
                    );
                    assert!(
                        !seq.contains(&Step::RecoveryWords),
                        "RecoveryWords must be absent when not encrypting (existing={})",
                        existing
                    );
                }
            }
        }
    }
}

#[test]
fn test_next_from_done_is_done() {
    let choices = Choices::default();
    assert_eq!(next(Step::Done, &choices), Step::Done);
}

#[test]
fn test_next_from_no_confirm_no_jump() {
    let choices = Choices {
        encryption_choice: Some(EncryptionChoice::No),
        ..Default::default()
    };
    assert_eq!(next(Step::NoConfirmSlide, &choices), Step::Phone);
}

#[test]
fn test_back_from_encrypt_question() {
    let choices = Choices {
        encryption_choice: Some(EncryptionChoice::Yes),
        ..Default::default()
    };
    assert_eq!(back(Step::EncryptQuestion, &choices), Some(Step::Password));
}

#[test]
fn test_back_from_password() {
    let choices = Choices::default();
    assert_eq!(back(Step::Password, &choices), Some(Step::ArchiveLocation));
}

#[test]
fn test_back_from_archive_location() {
    let choices = Choices::default();
    assert_eq!(
        back(Step::ArchiveLocation, &choices),
        Some(Step::InstallChoice)
    );
}

#[test]
fn test_back_from_install_choice() {
    let choices = Choices::default();
    assert_eq!(
        back(Step::InstallChoice, &choices),
        Some(Step::DateTimeLanguage)
    );
}

#[test]
fn test_back_from_date_time_language() {
    let choices = Choices::default();
    assert_eq!(back(Step::DateTimeLanguage, &choices), Some(Step::Network));
}

#[test]
fn test_back_from_network() {
    let choices = Choices::default();
    assert_eq!(back(Step::Network, &choices), Some(Step::FirstScreen));
}

#[test]
fn test_next_from_first_screen() {
    let choices = Choices::default();
    assert_eq!(next(Step::FirstScreen, &choices), Step::Network);
}

#[test]
fn test_next_from_network() {
    let choices = Choices::default();
    assert_eq!(next(Step::Network, &choices), Step::DateTimeLanguage);
}

#[test]
fn test_next_from_date_time_language() {
    let choices = Choices::default();
    assert_eq!(next(Step::DateTimeLanguage, &choices), Step::InstallChoice);
}

#[test]
fn test_next_from_install_choice() {
    let choices = Choices::default();
    assert_eq!(next(Step::InstallChoice, &choices), Step::ArchiveLocation);
}

#[test]
fn test_next_from_archive_location_new() {
    let choices = Choices {
        existing_archive: false,
        ..Default::default()
    };
    assert_eq!(next(Step::ArchiveLocation, &choices), Step::Password);
}

#[test]
fn test_next_from_password() {
    let choices = Choices::default();
    assert_eq!(next(Step::Password, &choices), Step::EncryptQuestion);
}

#[test]
fn test_next_from_encrypt_question_yes() {
    let choices = Choices {
        encryption_choice: Some(EncryptionChoice::Yes),
        ..Default::default()
    };
    assert_eq!(next(Step::EncryptQuestion, &choices), Step::YesConfirmSlide);
}

#[test]
fn test_next_from_encrypt_question_no() {
    let choices = Choices {
        encryption_choice: Some(EncryptionChoice::No),
        ..Default::default()
    };
    assert_eq!(next(Step::EncryptQuestion, &choices), Step::NoConfirmSlide);
}

#[test]
fn test_next_from_yes_confirm_slide() {
    let choices = Choices::default();
    assert_eq!(next(Step::YesConfirmSlide, &choices), Step::RecoveryWords);
}

#[test]
fn test_next_from_recovery_words() {
    let choices = Choices::default();
    assert_eq!(next(Step::RecoveryWords, &choices), Step::Phone);
}

#[test]
fn test_next_from_phone() {
    let choices = Choices::default();
    assert_eq!(next(Step::Phone, &choices), Step::Done);
}

#[test]
fn test_encryption_needs_empty_disk_default() {
    let c = Choices::default();
    assert!(!c.encryption_needs_empty_disk);
}

#[test]
fn test_encryption_needs_empty_disk_flag() {
    let c = Choices {
        encryption_needs_empty_disk: true,
        ..Default::default()
    };
    assert!(c.encryption_needs_empty_disk);
    // The flag does not influence the flow
    assert_eq!(next(Step::ArchiveLocation, &c), Step::Password);
}
