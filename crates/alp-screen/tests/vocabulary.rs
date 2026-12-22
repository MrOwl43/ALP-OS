// SPDX-License-Identifier: AGPL-3.0-or-later
//! One word for each thing (UX review proposal 8, approved 2026-12-22):
//! - one password, the "ALP-OS Password", on every page. Until then the
//!   encryption pages called it the "Archive Lock Password" (2026-12-14).
//! - "ALP-OS" is the system, "ALP-Archive" is the photos. "ALPArchive" is
//!   only the real name of the folder on a photos disk.
//! - "lock" is for the screen, "encrypt" is for the photos.

use serde_json::Value;

const EN: &str = include_str!("../../../ui/live/i18n/en.json");
const MAIN: &str = "ALP-OS Password";

fn texts() -> Value {
    serde_json::from_str(EN).unwrap()
}

#[test]
fn old_password_name_is_gone() {
    let lower = EN.to_lowercase();
    assert!(
        !lower.contains("alparchive password"),
        "use \"ALP-OS Password\" instead of \"ALPArchive password\""
    );
}

/// Owner, 0.2.89 field test: the power action is "Shut down" and its
/// progress "Shutting down…", never "Turn off", "Switching off" or
/// "Turning off" (in the texts and in the screen's own fallbacks).
#[test]
fn power_off_says_shut_down() {
    let power = include_str!("../src/power.rs");
    let pages = include_str!("../src/pages.rs");
    for (name, text) in [("en.json", EN), ("power.rs", power), ("pages.rs", pages)] {
        let lower = text.to_lowercase();
        for old in [
            "turn off system",
            "turn the computer off",
            "switching off",
            "turning off",
        ] {
            assert!(
                !lower.contains(old),
                "{name}: use \"Shut down\" instead of {old:?}"
            );
        }
    }
}

#[test]
fn the_management_password_is_the_alp_os_password() {
    let t = texts();
    for k in ["pw.label", "set.pw", "summary.password"] {
        assert_eq!(t[k], MAIN, "{k}");
    }
}

#[test]
fn the_password_has_one_name() {
    for (k, v) in texts().as_object().unwrap() {
        let v = v.as_str().unwrap_or_default();
        for old in ["Archive Lock Password", "ALP-Password", "ALP password"] {
            assert!(!v.contains(old), "{k}: say \"{MAIN}\", not {old:?}: {v}");
        }
    }
}

#[test]
fn alparchive_is_only_the_folder() {
    for (k, v) in texts().as_object().unwrap() {
        let v = v.as_str().unwrap_or_default();
        if v.contains("ALPArchive") {
            assert!(
                v.contains("folder"),
                "{k}: say ALP-OS (the system) or ALP-Archive (the photos): {v}"
            );
        }
    }
}

/// Texts about the screen's lock, a disk's switch, or someone else's lock.
const LOCK_IS_RIGHT: &[&str] = &[
    "home.lock",
    "home3.lock",
    "set.activity.d",
    "set.lockafter",
    "set.lockshow",
    "set.lockshow.d",
    "saver.note",
    "term.logged",
    "term.ended.d",
    "err.admin_shell.running",
    "disks.lock.wp",
    "install.reason.read_only",
    "lock.hidden",
    "lock.note",
    "lock.note.hidden",
    "lock3.hidden",
];

#[test]
fn lock_is_for_the_screen_and_encrypt_for_the_photos() {
    for (k, v) in texts().as_object().unwrap() {
        let v = v.as_str().unwrap_or_default().to_lowercase();
        let says = v.split(|c: char| !c.is_alphabetic()).any(|w| {
            matches!(
                w,
                "lock" | "locks" | "locked" | "locking" | "unlock" | "unlocked"
            )
        });
        assert!(
            !says || LOCK_IS_RIGHT.contains(&k.as_str()),
            "{k}: \"lock\" is for the screen; say encrypted, closed or open: {v}"
        );
    }
}

/// Notes for developers stay out of the texts.
#[test]
fn no_promises_of_later_versions() {
    for (k, v) in texts().as_object().unwrap() {
        let v = v.as_str().unwrap_or_default().to_lowercase();
        for old in [
            "more languages",
            "more choices",
            "in this alpha",
            "this alpha",
        ] {
            assert!(!v.contains(old), "{k}: {v}");
        }
    }
}
