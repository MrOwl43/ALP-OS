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
