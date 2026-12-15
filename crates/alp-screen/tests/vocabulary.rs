// SPDX-License-Identifier: AGPL-3.0-or-later
//! Fixed vocabulary (spec 0.2.89 section 1): the old password name must not
//! come back into any user-visible text. Owner decision 2026-12-14: one
//! password, the "ALP-OS Password"; on the encryption pages it is called
//! the "Archive Lock Password", always with a short note that it is the
//! same as the ALP-OS Password.

use serde_json::Value;

const EN: &str = include_str!("../../../ui/live/i18n/en.json");
const LOCK: &str = "Archive Lock Password";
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

/// The encryption, recovery and unlock pages (screen and web console).
const ENCRYPTION: &[&str] = &[
    "enc.row.d",
    "set.enc.d",
    "enc.1.a",
    "enc.2.title",
    "enc.2.sub.console",
    "enc.done",
    "protect.yes.sub",
    "protect.lead",
    "protect.enc.does",
    "protect.enc.does1",
    "protect.enc.pw.head",
    "protect.needs_pw",
    "protect.retype",
    "protect.why.pw",
    "where.pool.needs_pw",
    "where.serious.pw",
    "where.reopenpw.sub",
    "where.reopenpw.label",
    "rem.pwreopen.d",
    "summary.encrypted",
    "about.protection.password",
    "recovery.intro.password",
    "set.recovery.none",
    "unlock.title",
    "unlock.sub",
    "unlock.label",
];

#[test]
fn encryption_pages_say_archive_lock_password() {
    let t = texts();
    for k in ENCRYPTION {
        let v = t[*k].as_str().unwrap_or_else(|| panic!("{k} missing"));
        assert!(v.contains(LOCK), "{k} should say \"{LOCK}\": {v}");
    }
}

/// A title that names only the Archive Lock Password; the line under it
/// carries the note.
const TITLES: &[(&str, &str)] = &[
    ("enc.2.title", "enc.2.sub"),
    ("protect.enc.pw.head", "protect.enc.pw.lead"),
    ("unlock.title", "unlock.sub"),
];

#[test]
fn archive_lock_password_always_says_it_is_the_alp_os_password() {
    let t = texts();
    for (k, v) in t.as_object().unwrap() {
        let Some(v) = v.as_str() else { continue };
        if !v.contains(LOCK) || v.contains(MAIN) {
            continue;
        }
        let Some((_, note)) = TITLES.iter().find(|(title, _)| title == k) else {
            panic!("{k} names the {LOCK} without saying it is the {MAIN}: {v}");
        };
        let n = t[*note].as_str().unwrap_or_default();
        assert!(n.contains(MAIN), "{note} (under {k}) should say \"{MAIN}\"");
    }
}
