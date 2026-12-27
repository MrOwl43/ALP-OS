// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > About in 0.3 (plan 0.3 S15, demo 0.28 `settings` About tab):
//! an ALP-OS card (version and how it runs, the ALP-OS Password row, the
//! Updates row), an ALP-Archive card (its security row with the padlock
//! chip), and, when ALP-OS runs from the USB stick, an Installation card
//! offering to install on this computer. The hardware list of today's
//! About page ([`crate::about::specs`]) stays below the cards.
//!
//! Pure model over alpd's state; the Updates row is
//! [`crate::about::update_view`], unchanged.

use serde_json::Value;

use crate::home_view::{Chip, disk_gone};
use crate::model::setup::locked_files;

/// How this ALP-OS runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Installed on this computer.
    Installed,
    /// Running from the USB stick.
    Stick,
}

impl Mode {
    pub fn key(self) -> &'static str {
        match self {
            Mode::Installed => "about3.mode.installed",
            Mode::Stick => "about3.mode.stick",
        }
    }
}

/// The archive's security row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Security {
    /// Text key of the row's line.
    pub key: &'static str,
    pub chip: Chip,
    /// The padlock is closed (encrypted).
    pub closed: bool,
}

/// The cards' facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AboutView {
    /// The ALP-OS version, as alpd says it (`update.current`, else
    /// `system.release`); `None` if it says neither.
    pub version: Option<String>,
    pub mode: Mode,
    /// The ALP-OS Password is set (protection `password` or `strong`).
    pub password_set: bool,
    /// `None`: no archive yet (no ALP-Archive card).
    pub security: Option<Security>,
    /// What the family calls the archive (`archive.name`); `None`: it has
    /// no name yet.
    pub archive_name: Option<String>,
    /// What to say without a name: none was given, or (an encrypted archive
    /// that is not open) nobody can know it now.
    pub no_name: &'static str,
    /// Show the Installation card ("Install on this computer").
    pub offer_install: bool,
}

fn text(v: &Value) -> Option<String> {
    v.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// The security row: can't check while the disk is away, else the padlock.
pub fn security(w: &Value) -> Option<Security> {
    let state = w["archive"]["state"].as_str().unwrap_or("none");
    if matches!(state, "none" | "creating" | "failed") {
        return None;
    }
    Some(if disk_gone(w) {
        Security {
            key: "about3.sec.cannot",
            chip: Chip::CannotCheck,
            closed: false,
        }
    } else if locked_files(w) {
        Security {
            key: "about3.sec.encrypted",
            chip: Chip::Encrypted,
            closed: true,
        }
    } else {
        Security {
            key: "about3.sec.open",
            chip: Chip::NotEncrypted,
            closed: false,
        }
    })
}

/// The archive's name as alpd says it (hidden while the screen is locked).
pub fn archive_name(w: &Value) -> Option<String> {
    text(&w["archive"]["name"])
}

pub fn about_view(w: &Value) -> AboutView {
    let stick = w["hardware"]["on_stick"].as_bool() == Some(true);
    AboutView {
        version: text(&w["update"]["current"]).or_else(|| text(&w["system"]["release"])),
        mode: if stick { Mode::Stick } else { Mode::Installed },
        password_set: matches!(
            w["lock"]["protection"].as_str(),
            Some("password" | "strong")
        ),
        security: security(w),
        archive_name: archive_name(w),
        no_name: if w["archive"]["state"].as_str() == Some("open") {
            "about3.name.none"
        } else {
            "about3.name.closed"
        },
        // The installer must be there to offer it (`install.available`).
        offer_install: stick && w["install"]["available"].as_bool() == Some(true),
    }
}

/// Every text key this module names (checked against en.json).
pub const KEYS: &[&str] = &[
    "about3.alpos",
    "about3.version",
    "about3.mode.installed",
    "about3.mode.stick",
    "about3.pw.set",
    "about3.pw.none",
    "about3.archive",
    "about3.name.none",
    "about3.name.closed",
    "name3.label",
    "about3.sec.title",
    "about3.sec.cannot",
    "about3.sec.encrypted",
    "about3.sec.open",
    "about3.install.title",
    "about3.install.row",
    "about3.install.d",
    "about3.install.do",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Texts;
    use serde_json::json;

    #[test]
    fn an_installed_unencrypted_computer() {
        let w = json!({
            "update": {"current": "0.3.0"},
            "lock": {"protection": "password"},
            "archive": {"state": "open", "encrypted": false, "missing_disks": []}
        });
        let a = about_view(&w);
        assert_eq!(a.version.as_deref(), Some("0.3.0"));
        assert_eq!(a.mode, Mode::Installed);
        assert!(a.password_set);
        assert_eq!(a.security.unwrap().chip, Chip::NotEncrypted);
        assert!(!a.offer_install);
        assert_eq!((a.archive_name, a.no_name), (None, "about3.name.none"));
        let mut gone = w.clone();
        gone["archive"]["state"] = json!("missing");
        assert_eq!(about_view(&gone).no_name, "about3.name.closed");
        let mut w = w;
        w["archive"]["name"] = json!("Bill's ALP-Archive");
        let a = about_view(&w);
        assert_eq!(a.archive_name.as_deref(), Some("Bill's ALP-Archive"));
    }

    #[test]
    fn encrypted_gone_and_no_archive() {
        let mut w = json!({"archive": {"state": "open", "encrypted": true}});
        assert!(security(&w).unwrap().closed);
        w["archive"]["missing_disks"] = json!(["Toshiba"]);
        assert_eq!(security(&w).unwrap().chip, Chip::CannotCheck);
        assert_eq!(security(&json!({"archive": {"state": "none"}})), None);
        assert_eq!(security(&json!({})), None);
    }

    #[test]
    fn the_stick_offers_to_install_only_when_it_can() {
        let mut w = json!({"hardware": {"on_stick": true}, "system": {"release": " 0.3.0 "}});
        let a = about_view(&w);
        assert_eq!(a.mode, Mode::Stick);
        assert_eq!(a.version.as_deref(), Some("0.3.0"));
        assert!(!a.offer_install);
        w["install"] = json!({"available": true});
        assert!(about_view(&w).offer_install);
        assert!(!about_view(&w).password_set);
    }

    #[test]
    fn every_key_exists_in_the_english_texts() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        for k in KEYS {
            assert!(t.get(k).is_some(), "missing text {k}");
        }
    }
}
