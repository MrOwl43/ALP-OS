// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pure state machine for the ALP‑OS setup wizard.
//!
//! The wizard is linear but has two optional branches:
//!   * If an archive already exists on the target disk the password and
//!     encryption steps are skipped.
//!   * If the user chooses to encrypt the archive, a confirmation slide
//!     is shown, followed by a recovery‑word screen.
//!
//! The state machine is completely stateless – all decisions come from the
//! `Choices` value supplied by the UI.  It is deliberately tiny so that it
//! can be unit‑tested in isolation.

/// Every screen that can be shown during the setup wizard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// First screen: hardware check + language + resolution + scale.
    FirstScreen,
    /// Network configuration.
    Network,
    /// Date/time & language change.
    DateTimeLanguage,
    /// Choose where to install the archive.
    InstallChoice,
    /// Choose archive location (disk list).
    ArchiveLocation,
    /// Open an existing archive with the ALP-OS Password or the recovery words.
    UnlockExisting,
    /// Password entry (required if no existing archive).
    Password,
    /// Question: encrypt the archive?
    EncryptQuestion,
    /// Confirmation slide after choosing *No*.
    NoConfirmSlide,
    /// Confirmation slide after choosing *Yes*.
    YesConfirmSlide,
    /// Show the 15‑word recovery code.
    RecoveryWords,
    /// Phone setup page.
    Phone,
    /// Final Done screen.
    Done,
}

/// Result of the “Do you want to encrypt your archive?” question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncryptionChoice {
    Yes,
    No,
}

/// All user decisions that influence the flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Choices {
    /// Is an existing archive already present on the chosen disk?
    pub existing_archive: bool,

    /// User’s answer to the “Do you want to encrypt your ALP‑Archive?” question.
    /// `None` means the question has not yet been answered.
    pub encryption_choice: Option<EncryptionChoice>,

    /// Flag that indicates whether the disk must be empty for encryption.
    /// The flag is currently unused by the state‑machine but is exposed so that
    /// the UI can react to the “fallback to B” requirement.
    pub encryption_needs_empty_disk: bool,
}

impl Choices {
    /// The small “Encrypt my files” button on the *No* confirm screen: the
    /// choice becomes Yes, so the words step is reachable only through it.
    pub fn encrypt_from_no_screen(&mut self) {
        self.encryption_choice = Some(EncryptionChoice::Yes);
    }
}

/// Compute the next step in the wizard given the current step and the
/// user’s choices.  The function is total – it never returns `None`.
///
/// `EncryptQuestion` without an answer stays on the question (never panics,
/// never reaches the words).
pub fn next(step: Step, choices: &Choices) -> Step {
    use EncryptionChoice::*;
    use Step::*;

    match step {
        FirstScreen => Network,
        Network => DateTimeLanguage,
        DateTimeLanguage => InstallChoice,
        InstallChoice => ArchiveLocation,
        ArchiveLocation => {
            if choices.existing_archive {
                UnlockExisting
            } else {
                Password
            }
        }
        UnlockExisting => Phone,
        Password => EncryptQuestion,
        EncryptQuestion => match choices.encryption_choice {
            Some(No) => NoConfirmSlide,
            Some(Yes) => YesConfirmSlide,
            None => EncryptQuestion,
        },
        NoConfirmSlide => {
            if choices.encryption_choice == Some(Yes) {
                YesConfirmSlide
            } else {
                Phone
            }
        }
        YesConfirmSlide => RecoveryWords,
        RecoveryWords => Phone,
        Phone => Done,
        Done => Done, // total function
    }
}

/// Compute the previous step in the wizard given the current step
/// and the user’s choices.  Returns `None` when the flow cannot
/// go back any further (e.g. from `FirstScreen` or after `Done`).
///
/// The implementation respects the rules that the back‑navigation
/// cannot repeat the same step twice in a row – it simply walks
/// one step back in the graph defined by the wizard.
pub fn back(step: Step, choices: &Choices) -> Option<Step> {
    use EncryptionChoice::*;
    use Step::*;

    match step {
        FirstScreen => None,
        Network => Some(FirstScreen),
        DateTimeLanguage => Some(Network),
        InstallChoice => Some(DateTimeLanguage),
        ArchiveLocation => Some(InstallChoice),
        Password => Some(ArchiveLocation),
        EncryptQuestion => Some(Password),
        NoConfirmSlide => Some(EncryptQuestion),
        YesConfirmSlide => Some(EncryptQuestion),
        // Once the words were shown there is no way back to a slide that could
        // create a second code.
        RecoveryWords => None,
        UnlockExisting => Some(ArchiveLocation),
        Phone => {
            if choices.existing_archive {
                Some(UnlockExisting)
            } else {
                match choices.encryption_choice {
                    Some(Yes) => Some(RecoveryWords),
                    Some(No) => Some(NoConfirmSlide),
                    None => Some(EncryptQuestion),
                }
            }
        }
        Done => Some(Phone),
    }
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default, unused_mut)]
mod tests {
    use super::*;

    /// Helper that walks the wizard from a start step until it reaches
    /// `Step::Done`.  The returned vector contains every step visited.
    fn walk_flow(start: Step, mut choices: Choices) -> Vec<Step> {
        let mut seq = vec![start];
        let mut current = start;
        while current != Step::Done && seq.len() < 40 {
            let next = next(current, &choices);
            seq.push(next);
            current = next;
        }
        seq
    }

    #[test]
    fn test_existing_archive_skips_password_and_encryption() {
        let choices = Choices {
            existing_archive: true,
            ..Default::default()
        };
        let seq = walk_flow(Step::FirstScreen, choices);
        assert!(!seq.contains(&Step::Password));
        assert!(!seq.contains(&Step::EncryptQuestion));
        assert!(!seq.contains(&Step::RecoveryWords));
        assert_eq!(seq.last(), Some(&Step::Done));

        // After ArchiveLocation the existing archive is unlocked, then Phone.
        let idx = seq
            .iter()
            .position(|s| *s == Step::ArchiveLocation)
            .unwrap();
        assert_eq!(seq[idx + 1], Step::UnlockExisting);
        assert_eq!(seq[idx + 2], Step::Phone);
    }

    #[test]
    fn test_new_archive_encrypt_no() {
        let mut choices = Choices::default();
        choices.encryption_choice = Some(EncryptionChoice::No);
        let seq = walk_flow(Step::FirstScreen, choices);
        assert!(seq.contains(&Step::Password));
        assert!(seq.contains(&Step::EncryptQuestion));
        assert!(seq.contains(&Step::NoConfirmSlide));
        assert!(!seq.contains(&Step::RecoveryWords));
        assert_eq!(seq.last(), Some(&Step::Done));
    }

    #[test]
    fn test_new_archive_encrypt_yes() {
        let mut choices = Choices::default();
        choices.encryption_choice = Some(EncryptionChoice::Yes);
        let seq = walk_flow(Step::FirstScreen, choices);
        assert!(seq.contains(&Step::Password));
        assert!(seq.contains(&Step::EncryptQuestion));
        assert!(seq.contains(&Step::YesConfirmSlide));
        assert!(seq.contains(&Step::RecoveryWords));
        assert_eq!(seq.last(), Some(&Step::Done));
    }

    #[test]
    fn test_encrypt_my_files_button_sets_choice_yes() {
        let mut choices = Choices::default();
        choices.encryption_choice = Some(EncryptionChoice::No);
        assert_eq!(next(Step::NoConfirmSlide, &choices), Step::Phone);
        choices.encrypt_from_no_screen();
        assert_eq!(choices.encryption_choice, Some(EncryptionChoice::Yes));
        assert_eq!(next(Step::NoConfirmSlide, &choices), Step::YesConfirmSlide);
        assert_eq!(next(Step::YesConfirmSlide, &choices), Step::RecoveryWords);
    }

    #[test]
    fn test_words_only_reachable_with_yes() {
        for choice in [
            None,
            Some(EncryptionChoice::No),
            Some(EncryptionChoice::Yes),
        ] {
            let mut c = Choices::default();
            c.encryption_choice = choice;
            let seq = walk_flow(Step::FirstScreen, c);
            assert_eq!(
                seq.contains(&Step::RecoveryWords),
                choice == Some(EncryptionChoice::Yes)
            );
        }
    }

    #[test]
    fn test_existing_archive_has_unlock_step() {
        let mut c = Choices::default();
        c.existing_archive = true;
        assert_eq!(next(Step::ArchiveLocation, &c), Step::UnlockExisting);
        assert_eq!(next(Step::UnlockExisting, &c), Step::Phone);
        assert_eq!(back(Step::Phone, &c), Some(Step::UnlockExisting));
    }

    #[test]
    fn test_no_way_back_from_words() {
        assert_eq!(back(Step::RecoveryWords, &Choices::default()), None);
    }

    #[test]
    fn test_back_navigation_full_path() {
        let mut choices = Choices::default();
        choices.encryption_choice = Some(EncryptionChoice::Yes);

        // Done -> Phone
        assert_eq!(back(Step::Done, &choices), Some(Step::Phone));
        // Phone -> YesConfirmSlide
        assert_eq!(back(Step::Phone, &choices), Some(Step::RecoveryWords));
        // YesConfirmSlide -> EncryptQuestion
        assert_eq!(
            back(Step::YesConfirmSlide, &choices),
            Some(Step::EncryptQuestion)
        );
        // EncryptQuestion -> Password
        assert_eq!(back(Step::EncryptQuestion, &choices), Some(Step::Password));
        // Password -> ArchiveLocation
        assert_eq!(back(Step::Password, &choices), Some(Step::ArchiveLocation));
        // ArchiveLocation -> InstallChoice
        assert_eq!(
            back(Step::ArchiveLocation, &choices),
            Some(Step::InstallChoice)
        );
        // InstallChoice -> DateTimeLanguage
        assert_eq!(
            back(Step::InstallChoice, &choices),
            Some(Step::DateTimeLanguage)
        );
        // DateTimeLanguage -> Network
        assert_eq!(back(Step::DateTimeLanguage, &choices), Some(Step::Network));
        // Network -> FirstScreen
        assert_eq!(back(Step::Network, &choices), Some(Step::FirstScreen));
        // FirstScreen -> None
        assert_eq!(back(Step::FirstScreen, &choices), None);
    }

    #[test]
    fn test_back_from_phone_existing_archive() {
        let mut choices = Choices::default();
        choices.existing_archive = true;
        assert_eq!(back(Step::Phone, &choices), Some(Step::UnlockExisting));
    }

    #[test]
    fn test_back_from_phone_new_archive_no() {
        let mut choices = Choices::default();
        choices.encryption_choice = Some(EncryptionChoice::No);
        assert_eq!(back(Step::Phone, &choices), Some(Step::NoConfirmSlide));
    }

    #[test]
    fn test_back_from_phone_new_archive_yes() {
        let mut choices = Choices::default();
        choices.encryption_choice = Some(EncryptionChoice::Yes);
        assert_eq!(back(Step::Phone, &choices), Some(Step::RecoveryWords));
    }

    #[test]
    fn test_next_from_done_is_done() {
        let choices = Choices::default();
        assert_eq!(next(Step::Done, &choices), Step::Done);
    }

    #[test]
    fn test_next_from_no_confirm_no_jump() {
        let mut choices = Choices::default();
        choices.encryption_choice = Some(EncryptionChoice::No);
        assert_eq!(next(Step::NoConfirmSlide, &choices), Step::Phone);
    }

    #[test]
    fn test_encrypt_question_without_choice_stays() {
        let c = Choices::default();
        assert_eq!(next(Step::EncryptQuestion, &c), Step::EncryptQuestion);
        assert_eq!(back(Step::Phone, &c), Some(Step::EncryptQuestion));
    }

    #[test]
    fn test_back_from_encrypt_question() {
        let mut choices = Choices::default();
        choices.encryption_choice = Some(EncryptionChoice::Yes);
        assert_eq!(back(Step::EncryptQuestion, &choices), Some(Step::Password));
    }

    #[test]
    fn test_back_from_password() {
        let mut choices = Choices::default();
        assert_eq!(back(Step::Password, &choices), Some(Step::ArchiveLocation));
    }

    #[test]
    fn test_back_from_archive_location() {
        let mut choices = Choices::default();
        assert_eq!(
            back(Step::ArchiveLocation, &choices),
            Some(Step::InstallChoice)
        );
    }

    #[test]
    fn test_back_from_install_choice() {
        let mut choices = Choices::default();
        assert_eq!(
            back(Step::InstallChoice, &choices),
            Some(Step::DateTimeLanguage)
        );
    }

    #[test]
    fn test_back_from_date_time_language() {
        let mut choices = Choices::default();
        assert_eq!(back(Step::DateTimeLanguage, &choices), Some(Step::Network));
    }

    #[test]
    fn test_back_from_network() {
        let mut choices = Choices::default();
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
    fn test_next_from_archive_location_existing() {
        let mut choices = Choices::default();
        choices.existing_archive = true;
        assert_eq!(next(Step::ArchiveLocation, &choices), Step::UnlockExisting);
    }

    #[test]
    fn test_next_from_archive_location_new() {
        let mut choices = Choices::default();
        choices.existing_archive = false;
        assert_eq!(next(Step::ArchiveLocation, &choices), Step::Password);
    }

    #[test]
    fn test_next_from_password() {
        let choices = Choices::default();
        assert_eq!(next(Step::Password, &choices), Step::EncryptQuestion);
    }

    #[test]
    fn test_next_from_encrypt_question_yes() {
        let mut choices = Choices::default();
        choices.encryption_choice = Some(EncryptionChoice::Yes);
        assert_eq!(next(Step::EncryptQuestion, &choices), Step::YesConfirmSlide);
    }

    #[test]
    fn test_next_from_encrypt_question_no() {
        let mut choices = Choices::default();
        choices.encryption_choice = Some(EncryptionChoice::No);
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
}
