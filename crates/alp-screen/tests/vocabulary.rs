// SPDX-License-Identifier: AGPL-3.0-or-later
//! Fixed vocabulary (spec 0.2.89 section 1): the old password name must not
//! come back into any user-visible text.

const EN: &str = include_str!("../../../ui/live/i18n/en.json");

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
