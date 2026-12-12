// crates/alp-screen/src/settings_privacy.rs
//
// This module implements a pure state machine for the
// *Settings > Privacy* page.  It only tracks whether an
// ALP‑OS password has been set and whether the archive
// is encrypted.  From those two flags it derives the
// strings that should be shown in the UI and the icon
// state.
//
// The implementation is intentionally minimal – no
// encryption logic is performed – so it can be unit
// tested easily without external dependencies.
//
// The public API mirrors the specification:
//
//   enum IconState
//   struct Privacy
//   fn privacy_status(password_set: bool, encrypted: bool) -> Privacy
//
#![allow(clippy::field_reassign_with_default)]

/// The state of the icon shown on the privacy page.
///
/// * `Opened` – the archive is not encrypted.
/// * `Locked` – the archive is encrypted.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum IconState {
    Opened,
    Locked,
}

impl IconState {
    /// Return a color string that should be used for the icon.
    ///
    /// * `Opened` → `"orange"`
    /// * `Locked` → `"blue"`
    pub const fn color(&self) -> &'static str {
        match self {
            IconState::Opened => "orange",
            IconState::Locked => "blue",
        }
    }
}

/// The current status of the privacy settings.
///
/// The struct holds three pieces of information that are
/// displayed on the page:
///
/// * `password_line_key` – a key describing the password
///   status (set / not set).
/// * `archive_line_key` – a key describing the archive
///   encryption status (encrypted / unencrypted).
/// * `icon_state` – the icon that should be shown.
#[derive(Debug, PartialEq, Eq)]
pub struct Privacy {
    pub password_line_key: &'static str,
    pub archive_line_key: &'static str,
    pub icon_state: IconState,
}

/// Compute the `Privacy` struct from two booleans.
///
/// * `password_set` – whether an ALP‑OS password has been configured.
/// * `encrypted` – whether the archive is encrypted.
///
/// The mapping is deterministic and is used by the UI layer to
/// decide what text and icon to show.
pub fn privacy_status(password_set: bool, encrypted: bool) -> Privacy {
    let password_line_key = if password_set {
        "OS password: set"
    } else {
        "OS password: not set"
    };

    let archive_line_key = if encrypted {
        "Archive: encrypted"
    } else {
        "Archive: unencrypted"
    };

    let icon_state = if encrypted {
        IconState::Locked
    } else {
        IconState::Opened
    };

    Privacy {
        password_line_key,
        archive_line_key,
        icon_state,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_privacy_status_sets_correct_fields() {
        // No password, unencrypted archive
        let p = privacy_status(false, false);
        assert_eq!(p.password_line_key, "OS password: not set");
        assert_eq!(p.archive_line_key, "Archive: unencrypted");
        assert_eq!(p.icon_state, IconState::Opened);

        // Password set, unencrypted archive
        let p = privacy_status(true, false);
        assert_eq!(p.password_line_key, "OS password: set");
        assert_eq!(p.archive_line_key, "Archive: unencrypted");
        assert_eq!(p.icon_state, IconState::Opened);

        // No password, encrypted archive
        let p = privacy_status(false, true);
        assert_eq!(p.password_line_key, "OS password: not set");
        assert_eq!(p.archive_line_key, "Archive: encrypted");
        assert_eq!(p.icon_state, IconState::Locked);

        // Password set, encrypted archive
        let p = privacy_status(true, true);
        assert_eq!(p.password_line_key, "OS password: set");
        assert_eq!(p.archive_line_key, "Archive: encrypted");
        assert_eq!(p.icon_state, IconState::Locked);
    }

    #[test]
    fn test_icon_state_color() {
        assert_eq!(IconState::Opened.color(), "orange");
        assert_eq!(IconState::Locked.color(), "blue");
    }
}
