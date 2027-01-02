// SPDX-License-Identifier: AGPL-3.0-or-later
//! Static check: the last Continue of the setup, which starts the deletes,
//! never gets the keyboard by itself. Enter held down on the page before
//! would press it unread.

#[test]
fn the_last_continue_never_takes_the_keyboard() {
    let ready = include_str!("../src/setup/ready.rs");
    assert!(ready.contains("mark_guarded(&foot.go)"));
    assert!(!ready.contains("go.grab_focus()"));
}
