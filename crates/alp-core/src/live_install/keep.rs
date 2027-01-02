// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Install on this computer" on a system that has its archive: the archive
//! comes along (`"keep_archive": true`, ADR 0109). alpd names its disks from
//! its own record, never the screen. Every one is read where it is open, then
//! the archive is closed, and only then the installer starts; it refuses a
//! disk in use, and a plan without one of them. The installed system asks
//! once for the password or the words. An install that fails opens the
//! archive here again.

use std::time::Duration;

use alp_live::fail::Fail;
use alp_live::pool::{self, NotKept};
use alp_live::{archive, export, immich, immich_restore, importjob, secret};
use serde_json::{Value, json};

use super::bad;
use crate::live_api::{ARCHIVE_UNIT, close_archive, stop_gallery, systemctl};

/// How long an import may take to end after the file it copies now.
const COPY_STOP: Duration = Duration::from_secs(10);
/// How long the last backup of the gallery's database may take.
const BACKUP: Duration = Duration::from_secs(300);

/// Does `b` ask for it? Only with a disk for ALP-OS, and with no disks of
/// the screen's own choice for the archive. An old archive may be deleted
/// only where ALP-OS goes.
pub(super) fn asked(b: &Value) -> Result<bool, Fail> {
    match &b["keep_archive"] {
        Value::Null | Value::Bool(false) => return Ok(false),
        Value::Bool(true) => {}
        _ => return Err(bad("\"keep_archive\" is true or false.")),
    }
    let named = ["data", "reopen"].iter().any(|k| !b[*k].is_null());
    let system = &b["system"];
    let elsewhere = match &b["destroy_archive"] {
        Value::Null => false,
        Value::Array(all) => all.iter().any(|d| d != system),
        one => one != system,
    };
    if system.is_null() || named || elsewhere {
        return Err(bad("The archive that is open comes along with its disks."));
    }
    Ok(true)
}

/// `b` with the disks of the open archive, for the installer.
pub(super) fn with_disks(b: &Value) -> Result<Value, Fail> {
    let disks = pool::disks_to_keep().map_err(|e| refusal(&e))?;
    let mut b = b.clone();
    b["reopen"] = json!(disks);
    Ok(b)
}

fn refusal(e: &NotKept) -> Fail {
    match e {
        NotKept::NotOpen => Fail::new(
            "install.keep_closed",
            "Your ALP-Archive is not open. Connect its disk, then try again.",
        ),
        NotKept::NotWhole(why) => {
            eprintln!("alpd: install: the archive cannot come along: {why}");
            Fail::new(
                "install.keep_not_whole",
                "A disk of your ALP-Archive is missing. Connect all its disks, then try again.",
            )
        }
    }
}

/// Closes the archive for the installer. Nothing on any disk was changed.
pub(super) fn close() -> Result<(), String> {
    // They refuse to start meanwhile; one that slipped in ends here.
    if !importjob::stop(COPY_STOP) || !export::stop(COPY_STOP) {
        return Err("files are still being copied".into());
    }
    secret::shut()?;
    // The installed system brings the gallery back from it.
    if !immich_restore::backup_to_move(BACKUP) {
        return Err("the gallery's database could not be backed up".into());
    }
    if !stop_gallery() {
        return Err("the photo service did not stop".into());
    }
    if !close_archive() {
        return Err("the archive did not close".into());
    }
    Ok(())
}

/// The install did not end well: the archive is used here as before.
pub(super) fn open_again() {
    if !archive::is_open() {
        systemctl(&["start", "--no-block", ARCHIVE_UNIT]);
        systemctl(&["start", "--no-block", immich::UNIT]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_screen_never_names_the_disks_of_the_archive() {
        let sys = json!({"system": "sda"});
        assert!(!asked(&sys).unwrap());
        let keep = json!({"system": "sda", "keep_archive": true});
        assert!(asked(&keep).unwrap());
        let old = json!({"system": "sda", "keep_archive": true, "destroy_archive": ["sda"]});
        assert!(asked(&old).unwrap(), "an old archive where ALP-OS goes");
        for (key, v) in [
            ("data", json!(["sdb"])),
            ("reopen", json!(["sdb"])),
            ("destroy_archive", json!("sdb")),
            ("destroy_archive", json!(["sda", "sdb"])),
            ("system", Value::Null),
            ("keep_archive", json!("yes")),
        ] {
            let mut b = keep.clone();
            b[key] = v;
            assert!(asked(&b).is_err(), "{key}");
        }
    }

    #[test]
    fn an_archive_that_is_not_open_stops_the_install() {
        // No archive on this machine.
        let e = with_disks(&json!({"system": "sda"})).unwrap_err();
        assert_eq!(e.key, "install.keep_closed");
        let e = refusal(&NotKept::NotWhole("x".into()));
        assert_eq!(e.key, "install.keep_not_whole");
    }
}
