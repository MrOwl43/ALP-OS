// SPDX-License-Identifier: AGPL-3.0-or-later

//! The HTTP status for every error key `status_for` names (batch K89 task
//! K5, local model; reviewed and completed to every match arm). A key that
//! moves to another status, or drops out, fails here first: the screen,
//! the web console and the phone app read these codes.

use super::status_for;

const TABLE: &[(&str, u16)] = &[
    ("chain.none", 404),
    ("wifi.not_found", 404),
    ("archive.not_found", 404),
    ("chain.exists", 409),
    ("wifi.busy", 409),
    ("wifi.no_device", 409),
    ("archive.exists", 409),
    ("archive.busy", 409),
    ("setup.busy", 409),
    ("archive.not_creating", 409),
    ("archive.not_open", 409),
    ("update.busy", 409),
    ("update.unsupported", 409),
    ("update.none", 409),
    ("update.fixed_start", 409),
    ("restore.not_asked", 409),
    ("update.running", 409),
    ("network.offline", 409),
    ("archive.refused", 422),
    ("archive.forget", 409),
    ("format.confirm_stale", 409),
    ("archive.critical", 409),
    ("immich.starting", 503),
    ("locked", 409),
    ("index.exists", 409),
    ("state.not_ready", 409),
    ("password.wrong", 403),
    ("recovery.wrong", 403),
    ("disk.locked", 403),
    ("disk.open", 409),
    ("prefs.invalid", 422),
    ("setup.invalid", 422),
    ("display.busy", 409),
    ("display.no_pending", 409),
    ("clock.synced", 409),
    ("clock.no_zone", 409),
    ("log.none", 404),
    ("log.no_drive", 404),
    ("log.read", 500),
    ("clock.sync", 500),
    ("clock.not_set", 500),
    ("display.not_found", 404),
    ("display.unavailable", 503),
    ("display.failed", 500),
    ("disk.eject_failed", 500),
    ("disk.rename_failed", 500),
    ("disk.rename_kind", 422),
    ("disk.rename_name", 422),
    ("console.locked", 401),
    ("recovery.failed", 500),
    ("password.wait", 429),
    ("chain.wait", 429),
    ("index.busy", 409),
    ("recovery.not_ready", 409),
    ("recovery.old_archive", 409),
    ("recovery.not_encrypted", 409),
    ("recovery.exists", 409),
    ("recovery.no_pending", 409),
    ("recovery.expired", 410),
    ("recovery.commit_gone", 410),
    ("recovery.commit_wrong", 422),
    ("disk.not_found", 404),
    ("disk.changed", 409),
    ("disk.refused", 422),
    ("media.not_found", 404),
    ("media.not_open", 409),
    ("media.busy", 409),
    ("media.refused", 422),
    ("media.type", 422),
    ("home.no_photos", 422),
    ("media.too_large", 413),
    ("media.failed", 500),
    ("media.unreadable", 500),
    ("request.forbidden", 403),
    ("phone.reset_gone", 410),
    ("terminal.running", 409),
    ("terminal.no_password", 409),
    ("pair.no_archive", 409),
    ("admin_shell.running", 409),
    ("admin_shell.no_password", 409),
    ("admin_shell.unavailable", 404),
    ("admin_shell.failed", 500),
    ("user_shell.running", 409),
    ("user_shell.no_password", 409),
    ("user_shell.no_archive", 409),
    ("user_shell.unavailable", 404),
    ("user_shell.failed", 500),
    ("admin_shell.pty", 400),
    ("user_shell.pty", 400),
    ("tunnel.relay", 422),
    ("tunnel.relay_unreachable", 422),
    ("tunnel.not_checked", 422),
    ("tunnel.no_relay", 409),
    ("tunnel.not_ready", 409),
    ("tunnel.no_password", 409),
    ("tunnel.failed", 500),
    ("terminal.failed", 500),
    ("console.tty2", 500),
    ("index.missing", 404),
    ("index.failed", 500),
    ("internal", 500),
    ("immich.failed", 500),
    ("reset.failed", 500),
    ("reset.installed", 409),
    ("reset.pool", 409),
    ("reset.disks", 409),
    ("reset.running", 409),
];

#[test]
fn every_error_key_keeps_its_status() {
    for &(key, code) in TABLE {
        assert_eq!(status_for(key), code, "{key}");
    }
}

#[test]
fn no_key_is_listed_twice() {
    for (i, (a, _)) in TABLE.iter().enumerate() {
        assert!(!TABLE[i + 1..].iter().any(|(b, _)| a == b), "{a}");
    }
}

#[test]
fn unknown_keys_are_bad_requests() {
    for key in ["", "some.unknown.key", "LOCKED", "password.wrong "] {
        assert_eq!(status_for(key), 400, "{key:?}");
    }
}
