// SPDX-License-Identifier: AGPL-3.0-or-later
//! Privacy status logic for the About window and lock icon
//!
//! The module exposes a small data structure and a helper function
//! to determine which i18n keys and icon state should be displayed
//! depending on whether the OS password is set and whether the
//! archive is encrypted.

/// Visual state of the lock icon used in the UI.
///
/// * `Open`  – the padlock is open (archive **not** encrypted,
///   icon colour orange).
/// * `Locked` – the padlock is locked (archive **encrypted**,
///   icon colour blue).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconState {
    /// Padlock is open – archive **not** encrypted (orange).
    Open,
    /// Padlock is locked – archive **encrypted** (blue).
    Locked,
}

impl IconState {
    /// Return the colour associated with the icon state.
    ///
    /// Used by the UI layer to decide which colour to paint the icon.
    pub const fn color(&self) -> &'static str {
        match self {
            IconState::Open => "orange",
            IconState::Locked => "blue",
        }
    }
}

/// Holds the i18n keys for the two privacy lines and the icon state.
///
/// All string fields are `&'static str` to keep the function
/// free of allocations and to guarantee that the keys are available
/// at compile time (the keys must exist in `en.json`).
#[derive(Debug, PartialEq, Eq)]
pub struct Privacy {
    /// i18n key for the OS password line.
    pub password_line_key: &'static str,
    /// i18n key for the archive encryption line.
    pub archive_line_key: &'static str,
    /// Icon state to be used by the lock icon renderer.
    pub icon_state: IconState,
}

/// Determine the privacy status to be displayed.
///
/// * `password_set` – true if the OS password is configured.
/// * `encrypted`    – true if the archive is encrypted.
///
/// Returns a `Privacy` struct containing the appropriate i18n keys
/// and the icon state.  The keys used here must be present in the
/// `en.json` i18n file (see task A13).
pub fn privacy_status(password_set: bool, encrypted: bool) -> Privacy {
    let password_line_key = if password_set {
        "about.password_set"
    } else {
        "about.password_unset"
    };

    let archive_line_key = if encrypted {
        "about.archive_encrypted"
    } else {
        "about.archive_not_encrypted"
    };

    let icon_state = if encrypted {
        IconState::Locked
    } else {
        IconState::Open
    };

    Privacy {
        password_line_key,
        archive_line_key,
        icon_state,
    }
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default, unused_mut)]
mod tests {
    use super::*;

    #[test]
    fn test_password_set_and_encrypted() {
        let priv_status = privacy_status(true, true);
        assert_eq!(priv_status.password_line_key, "about.password_set");
        assert_eq!(priv_status.archive_line_key, "about.archive_encrypted");
        assert_eq!(priv_status.icon_state, IconState::Locked);
    }

    #[test]
    fn test_password_set_and_not_encrypted() {
        let priv_status = privacy_status(true, false);
        assert_eq!(priv_status.password_line_key, "about.password_set");
        assert_eq!(priv_status.archive_line_key, "about.archive_not_encrypted");
        assert_eq!(priv_status.icon_state, IconState::Open);
    }

    #[test]
    fn test_password_not_set_and_encrypted() {
        let priv_status = privacy_status(false, true);
        assert_eq!(priv_status.password_line_key, "about.password_unset");
        assert_eq!(priv_status.archive_line_key, "about.archive_encrypted");
        assert_eq!(priv_status.icon_state, IconState::Locked);
    }

    #[test]
    fn test_password_not_set_and_not_encrypted() {
        let priv_status = privacy_status(false, false);
        assert_eq!(priv_status.password_line_key, "about.password_unset");
        assert_eq!(priv_status.archive_line_key, "about.archive_not_encrypted");
        assert_eq!(priv_status.icon_state, IconState::Open);
    }
}
