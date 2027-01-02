// SPDX-License-Identifier: AGPL-3.0-or-later
//! What happens when the archive runs full, and the one place that pauses
//! phone uploads (a file that nginx looks for).
//!
//! With little room left only new photos are refused: the photo service
//! keeps running, because deleting photos and emptying the recycle bin go
//! through it, and that is how the person makes room. It is stopped only
//! when almost nothing is left, so that its database never meets a full
//! disk.

use std::path::Path;
use std::sync::Mutex;

use alp_live::index;

use crate::live_api::lock;

/// How much room the archive has, from bad to worse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Room {
    #[default]
    Enough,
    /// New photos are refused; everything else goes on.
    NoUploads,
    /// The photo service is stopped too.
    Stopped,
}

/// The level that stops the photo service: far below the reserve.
fn last_stop(size: u64) -> u64 {
    (size / 500).clamp(256 << 20, 2 << 30)
}

/// The room on one file system, after `before`. Going back up needs clearly
/// more room than going down, so that it never flips to and fro.
fn room(before: Room, size: u64, free: u64) -> Room {
    let reserve = index::reserve(size);
    let stop = last_stop(size);
    let (stop, reserve) = match before {
        Room::Enough => (stop, reserve),
        Room::NoUploads => (stop, reserve + reserve / 4),
        Room::Stopped => (stop + stop / 2, reserve + reserve / 4),
    };
    if free < stop {
        Room::Stopped
    } else if free < reserve {
        Room::NoUploads
    } else {
        Room::Enough
    }
}

/// The worst of several file systems (size, free); `None` when none
/// answered, and then nothing changes.
pub fn worst(before: Room, of: impl IntoIterator<Item = (u64, u64)>) -> Option<Room> {
    of.into_iter()
        .map(|(size, free)| room(before, size, free))
        .max()
}

/// Why phone uploads are paused. Two watchers and an install each know one
/// reason; only together do they decide, so that none lifts the other's pause.
#[derive(Debug, Default)]
struct Reasons {
    critical: Option<bool>,
    full: Option<bool>,
    /// The archive is on its way to the installed system (ADR 0109).
    moving: bool,
    /// What the file says now; `None`: not known.
    written: Option<bool>,
}

impl Reasons {
    /// Paused, allowed, or `None` while a reason is not known yet (alpd just
    /// started): then it stays as it is.
    fn want(&self) -> Option<bool> {
        match (self.critical, self.full) {
            _ if self.moving => Some(true),
            (Some(true), _) | (_, Some(true)) => Some(true),
            (Some(false), Some(false)) => Some(false),
            _ => None,
        }
    }
}

/// The pause of phone uploads and its reasons.
#[derive(Debug, Default)]
pub struct UploadPause(Mutex<Reasons>);

impl UploadPause {
    pub fn critical(&self, on: bool) {
        self.set(|r| r.critical = Some(on), write_map);
    }

    pub fn full(&self, on: bool) {
        self.set(|r| r.full = Some(on), write_map);
    }

    /// True: nothing new is taken from now on (or, with `on` false, this
    /// reason is gone).
    pub fn moving(&self, on: bool) -> bool {
        self.set(|r| r.moving = on, write_map);
        !on || lock(&self.0).written == Some(true)
    }

    /// Asked again at every look, so a write that failed is tried again.
    fn set(&self, reason: impl FnOnce(&mut Reasons), write: impl FnOnce(bool) -> bool) {
        let mut r = lock(&self.0);
        reason(&mut r);
        let Some(on) = r.want() else { return };
        if r.written == Some(on) {
            return;
        }
        eprintln!(
            "alpd: phone uploads {} (at risk: {}, full: {}, moving: {})",
            if on { "paused" } else { "allowed" },
            r.critical.unwrap_or(false),
            r.full.unwrap_or(false),
            r.moving
        );
        r.written = write(on).then_some(on);
    }
}

/// Pause (or allow again) phone uploads: a file nginx looks for at every
/// upload (`$alp_critical`). No reload, which would cut off the downloads
/// under way. True when done.
fn write_map(on: bool) -> bool {
    const MAP: &str = "/run/alp/uploads-paused";
    // Never the test machine's own nginx.
    if cfg!(test) {
        return true;
    }
    if on == Path::new(MAP).exists() {
        return true;
    }
    let written = if on {
        std::fs::write(MAP, "")
    } else {
        std::fs::remove_file(MAP)
    };
    if let Err(e) = written {
        eprintln!("alpd: upload pause file: {}", e.kind());
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    #[test]
    fn a_full_archive_refuses_photos_and_keeps_the_photo_service() {
        let size = 10_000 * GB;
        let at = |before, free| room(before, size, free);
        assert_eq!(at(Room::Enough, 201 * GB), Room::Enough);
        assert_eq!(at(Room::Enough, 199 * GB), Room::NoUploads);
        assert_eq!(at(Room::Enough, 3 * GB), Room::NoUploads);
        assert_eq!(at(Room::NoUploads, GB), Room::Stopped);
        // The smallest index: the last stop is still below the reserve.
        assert!(last_stop(GB) < index::reserve(GB));
    }

    #[test]
    fn it_never_flips_around_one_level() {
        let size = 10_000 * GB;
        assert_eq!(room(Room::NoUploads, size, 201 * GB), Room::NoUploads);
        assert_eq!(room(Room::NoUploads, size, 251 * GB), Room::Enough);
        assert_eq!(room(Room::Stopped, size, 2 * GB + GB / 2), Room::Stopped);
        assert_eq!(room(Room::Stopped, size, 4 * GB), Room::NoUploads);
    }

    #[test]
    fn the_worst_disk_counts_and_no_answer_changes_nothing() {
        let r = worst(Room::Enough, [(100 * GB, 50 * GB), (100 * GB, GB)]);
        assert_eq!(r, Some(Room::NoUploads));
        assert_eq!(worst(Room::NoUploads, []), None);
    }

    #[test]
    fn no_watcher_lifts_the_pause_of_the_other() {
        let p = UploadPause::default();
        let wrote = std::cell::RefCell::new(Vec::new());
        let set = |f: fn(&mut Reasons), ok: bool| {
            p.set(f, |on| {
                wrote.borrow_mut().push(on);
                ok
            });
        };
        // Just started: a pause left by the alpd before is not lifted.
        set(|r| r.full = Some(false), true);
        assert!(wrote.borrow().is_empty());
        set(|r| r.critical = Some(true), true);
        set(|r| r.full = Some(true), true);
        set(|r| r.critical = Some(false), true);
        assert_eq!(*wrote.borrow(), [true], "still full");
        // A write that failed is tried again at the next look.
        set(|r| r.full = Some(false), false);
        set(|r| r.full = Some(false), true);
        set(|r| r.full = Some(false), true);
        assert_eq!(*wrote.borrow(), [true, false, false]);
    }

    #[test]
    fn an_install_pauses_uploads_whatever_the_watchers_say() {
        let p = UploadPause::default();
        assert!(p.moving(true), "also before the first look");
        p.critical(false);
        p.full(false);
        assert_eq!(lock(&p.0).written, Some(true));
        assert!(p.moving(false));
        assert_eq!(lock(&p.0).written, Some(false));
        p.full(true);
        assert!(p.moving(true) && p.moving(false));
        assert_eq!(lock(&p.0).written, Some(true), "still full");
    }
}
