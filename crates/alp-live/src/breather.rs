// SPDX-License-Identifier: AGPL-3.0-or-later
//! Backups stop for a moment while a short piece of work needs the disk
//! (making the Secret folder; ADR 0057, 2026-12-28).
//!
//! The photo service and the other programs that write are frozen: the
//! kernel stops them between two steps, nothing is ended, and a phone's
//! upload goes on where it was. alpd's own copies wait at [`gate`].
//!
//! It always ends: when the [`Held`] goes, after its limit whatever happens
//! to the work, and when alpd starts or ends ([`let_go_of_old`]).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const CGROUPS: &str = "/sys/fs/cgroup";
/// The photo service's manager; its units are somewhere below.
const PHOTOS: &str = "user.slice/user-50000.slice/user@50000.service";
const PHOTO_SERVER: &str = "immich-server.service";
/// The full file manager's copies, and the face search's notes.
const OTHERS: [&str; 2] = [
    "system.slice/alp-files.service",
    "system.slice/alp-faces-sync.service",
];

/// Until when; and which hold it is, so that a late one ends no other.
static NOW: Mutex<(Option<Instant>, u64)> = Mutex::new((None, 0));

fn now() -> MutexGuard<'static, (Option<Instant>, u64)> {
    NOW.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Backups stand still until this goes, or its limit is over.
#[must_use]
pub struct Held(u64);

/// Stop what writes, for `limit` at most. One at a time: a second one takes
/// the place of the first.
pub fn hold(limit: Duration) -> Held {
    let number = {
        let mut n = now();
        n.0 = Some(Instant::now() + limit);
        n.1 += 1;
        // Only with somebody there who ends it.
        let number = n.1;
        if std::thread::Builder::new()
            .name("breather".into())
            .spawn(move || {
                std::thread::sleep(limit);
                end(number);
            })
            .is_ok()
        {
            freeze(Path::new(CGROUPS), true);
        }
        number
    };
    Held(number)
}

impl Drop for Held {
    fn drop(&mut self) {
        end(self.0);
    }
}

fn end(number: u64) {
    let mut n = now();
    if n.1 == number && n.0.take().is_some() {
        freeze(Path::new(CGROUPS), false);
    }
}

/// alpd's own copies call this for every block: it comes back when the
/// backups go on.
pub fn gate() {
    while now().0.is_some_and(|t| Instant::now() < t) {
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// What an alpd left standing still goes on: when the next one starts, when
/// one ends in any way (`alpd go-on`, in its unit), and before the photo
/// service is stopped, as a frozen program cannot end.
pub fn let_go_of_old() {
    freeze(Path::new(CGROUPS), false);
}

/// The kernel's switch of each program that is there. Not there: not running.
fn freeze(root: &Path, on: bool) {
    let mut at: Vec<PathBuf> = OTHERS.iter().map(|o| root.join(o)).collect();
    match find(&root.join(PHOTOS), 3) {
        Some(d) => at.push(d),
        None if on => eprintln!("alpd: no photo service is running to stop for a moment"),
        None => {}
    }
    for d in at.iter().filter(|d| d.is_dir()) {
        if let Err(e) = fs::write(d.join("cgroup.freeze"), if on { "1" } else { "0" }) {
            let what = if on { "stop" } else { "go on" };
            eprintln!("alpd: backups could not {what} for a moment: {}", e.kind());
        }
    }
}

fn find(at: &Path, deep: u32) -> Option<PathBuf> {
    let mut below = Vec::new();
    for e in fs::read_dir(at).ok()?.flatten() {
        if e.file_name() == PHOTO_SERVER {
            return Some(e.path());
        }
        if deep > 0 && e.file_type().is_ok_and(|t| t.is_dir()) {
            below.push(e.path());
        }
    }
    below.iter().find_map(|b| find(b, deep - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_photo_server_is_found_and_its_database_goes_on() {
        let d = std::env::temp_dir().join(format!("alp-breather-{}", std::process::id()));
        let server = d.join(PHOTOS).join("app.slice").join(PHOTO_SERVER);
        let database = d.join(PHOTOS).join("app.slice/immich-postgres.service");
        let files = d.join(OTHERS[0]);
        for p in [&server, &database, &files] {
            fs::create_dir_all(p).unwrap();
        }
        let says = |p: &Path| fs::read_to_string(p.join("cgroup.freeze")).ok();
        freeze(&d, true);
        assert_eq!(says(&server).as_deref(), Some("1"));
        assert_eq!(says(&files).as_deref(), Some("1"));
        assert_eq!(says(&database), None);
        assert!(!d.join(OTHERS[1]).exists());
        freeze(&d, false);
        assert_eq!(says(&server).as_deref(), Some("0"));
        assert_eq!(says(&files).as_deref(), Some("0"));
        fs::remove_dir_all(&d).unwrap();
    }

    /// One test, because there is one hold in the whole program.
    #[test]
    fn copies_wait_and_always_go_on() {
        let waited = || {
            let t = Instant::now();
            gate();
            t.elapsed()
        };
        assert!(waited() < Duration::from_millis(50));
        // Until the work is done.
        let h = hold(Duration::from_secs(30));
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(h);
        });
        let w = waited();
        assert!(
            w >= Duration::from_millis(200) && w < Duration::from_secs(10),
            "{w:?}"
        );
        t.join().unwrap();
        // The work never ends: the limit does.
        let stuck = hold(Duration::from_millis(300));
        assert!(waited() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(now().0, None);
        // Its end, much later, ends no other one's.
        let other = hold(Duration::from_secs(30));
        drop(stuck);
        assert!(now().0.is_some());
        drop(other);
        assert_eq!(now().0, None);
    }
}
