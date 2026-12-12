// SPDX-License-Identifier: AGPL-3.0-or-later
//! Integration tests for the privacy module in the `alp_screen` crate.

use alp_screen::privacy::{IconState, privacy_status};

#[test]
fn privacy_matrix_password_set_and_encrypted() {
    let priv_status = privacy_status(true, true);
    assert_eq!(priv_status.password_line_key, "about.password_set");
    assert_eq!(priv_status.archive_line_key, "about.archive_encrypted");
    assert_eq!(priv_status.icon_state, IconState::Locked);
}

#[test]
fn privacy_matrix_password_set_and_not_encrypted() {
    let priv_status = privacy_status(true, false);
    assert_eq!(priv_status.password_line_key, "about.password_set");
    assert_eq!(priv_status.archive_line_key, "about.archive_not_encrypted");
    assert_eq!(priv_status.icon_state, IconState::Open);
}

#[test]
fn privacy_matrix_password_not_set_and_encrypted() {
    let priv_status = privacy_status(false, true);
    assert_eq!(priv_status.password_line_key, "about.password_unset");
    assert_eq!(priv_status.archive_line_key, "about.archive_encrypted");
    assert_eq!(priv_status.icon_state, IconState::Locked);
}

#[test]
fn privacy_matrix_password_not_set_and_not_encrypted() {
    let priv_status = privacy_status(false, false);
    assert_eq!(priv_status.password_line_key, "about.password_unset");
    assert_eq!(priv_status.archive_line_key, "about.archive_not_encrypted");
    assert_eq!(priv_status.icon_state, IconState::Open);
}

#[test]
fn icon_state_colors() {
    assert_eq!(IconState::Open.color(), "orange");
    assert_eq!(IconState::Locked.color(), "blue");
}
