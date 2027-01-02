// SPDX-License-Identifier: AGPL-3.0-or-later
//! What alpd does with its open archive for "Install on this computer"
//! (ADR 0109): the order is in `live_install/keep.rs`.

use std::sync::Arc;
use std::time::Duration;

use alp_live::fail::Fail;
use alp_live::{export, immich, immich_restore, importjob, reboot_schedule, secret};
use serde_json::Value;

use super::{ARCHIVE_UNIT, Live, bounded, close_archive, stop_gallery, systemctl};
use crate::{live_fileman, live_install};

/// How long a copy may take to end after the file it copies now.
const COPY_STOP: Duration = Duration::from_secs(10);

/// The archive that is open on this system.
pub(super) struct Open(pub(super) Arc<Live>);

impl live_install::Archive for Open {
    fn free(&self) -> bool {
        // The install that asks is no reason.
        let busy = reboot_schedule::Busy {
            install: false,
            ..self.0.busy_for_restart()
        };
        reboot_schedule::skip_reason(&busy).is_none()
    }

    fn stop_copies(&self) -> bool {
        live_fileman::stop();
        importjob::stop(COPY_STOP)
            && export::stop(COPY_STOP)
            && secret::shut()
                .inspect_err(|e| eprintln!("alpd: secret folder: still open: {e}"))
                .is_ok()
    }

    fn pause_uploads(&self) -> bool {
        // The pause refuses new ones; the restart ends those under way.
        self.0.upload_pause.moving(true)
            && bounded("systemctl", &["try-restart", "nginx.service"], 30)
    }

    fn save_gallery(&self) -> bool {
        immich_restore::backup_to_move()
    }

    fn stop_gallery(&self) -> bool {
        stop_gallery()
    }

    fn close(&self) -> bool {
        close_archive()
    }

    fn open_again(&self) {
        // Also when it is open now: its close may still be running, and
        // these then come after it.
        systemctl(&["start", "--no-block", ARCHIVE_UNIT]);
        systemctl(&["start", "--no-block", immich::UNIT]);
        self.0.upload_pause.moving(false);
    }
}

impl Live {
    /// An install that takes the open archive along closes it: not while
    /// files are copied or a job works on it.
    pub(super) fn free_to_keep(&self, b: &Value) -> Result<(), Fail> {
        if b["keep_archive"].as_bool() != Some(true) {
            return Ok(());
        }
        match reboot_schedule::skip_reason(&self.busy_for_restart()) {
            None => Ok(()),
            Some(why) => {
                eprintln!("alpd: install: the archive is in use: {why}");
                Err(live_install::keep_busy())
            }
        }
    }
}
