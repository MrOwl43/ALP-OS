// SPDX-License-Identifier: AGPL-3.0-or-later
//! Fixed vocabulary (spec 0.2.89 section 1): the old password name must not
//! come back into any user-visible text. Owner decision 2026-12-14: one
//! password, the "ALP-OS Password". The encryption pages called it "Archive
//! Lock Password" too, until the owner chose the one name everywhere
//! (2026-12-29).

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
            "\"turn off\"",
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
    for k in ["pw.label", "set.pw", "summary.password", "unlock.label"] {
        assert_eq!(t[k], MAIN, "{k}");
    }
    for k in ["unlock.title", "unlock.sub"] {
        assert!(t[k].as_str().unwrap_or_default().contains(MAIN), "{k}");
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
    "protect.needs_pw",
    "where.pool.needs_pw",
    "where.serious.pw",
    "where.reopenpw.sub",
    "where.reopenpw.label",
    "rem.pwreopen.d",
    "about.protection.password",
    "recovery.intro.password",
    "set.recovery.none",
];

#[test]
fn one_name_for_the_password_everywhere() {
    let t = texts();
    for k in ENCRYPTION {
        let v = t[*k].as_str().unwrap_or_else(|| panic!("{k} missing"));
        assert!(v.contains(MAIN), "{k} should say \"{MAIN}\": {v}");
    }
    assert!(!EN.contains(LOCK), "use \"{MAIN}\" instead of \"{LOCK}\"");
}

/// Owner, 2026-12-29: an explanation is one sentence or two on the screen,
/// the rest stands behind a "?" (`<key>.more`).
#[test]
fn what_stands_behind_a_question_mark_has_its_text() {
    let t = texts();
    for (k, more) in t.as_object().unwrap() {
        let Some(key) = k.strip_suffix(".more") else {
            continue;
        };
        let more = more.as_str().unwrap();
        let Some(first) = t[key].as_str() else {
            continue;
        };
        // A whole sentence, or the name of a row.
        let row = !first.contains(['.', ',', ':', '!']);
        assert!(row || first.ends_with('.'), "{key}: {first}");
        assert!(!more.contains('{'), "{k}: a value cannot be filled in here");
        assert!(!first.contains(more), "{k} says the same again");
    }
}
