// SPDX-License-Identifier: AGPL-3.0-or-later
//! Static check: the last Continue of the setup, which starts the deletes,
//! never gets the keyboard by itself. Enter held down on the page before
//! would press it unread.

#[test]
fn the_last_continue_never_takes_the_keyboard() {
    let setup = include_str!("../src/setup.rs");
    assert!(setup.contains("mark_guarded(&ui.summary_go)"));
    assert!(!setup.contains("summary_go.grab_focus()"));
}
