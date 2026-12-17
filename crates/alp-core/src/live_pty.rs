// SPDX-License-Identifier: AGPL-3.0-or-later
//! The screen's terminal window (ADR 0047): the screen makes a
//! pseudo-terminal with its terminal widget and sends its number N; alpd
//! starts the shell's unit on `/dev/pts/N`. Before that, alpd checks that
//! the number names a real pty slave that belongs to the screen's user, so
//! a shell is never attached to someone else's terminal.

use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt};

use alp_live::fail::Fail;
use serde_json::Value;

/// The screen's user (image/extra/usr/lib/sysusers.d/alp-kiosk.conf).
pub const SCREEN_USER: &str = "alp-kiosk";
/// Larger than any pty number the kernel hands out (`kernel.pty.max`).
const MAX_PTS: u64 = 1 << 20;

/// `pts` in a start request: a plain non-negative number.
pub fn pts_of(body: &Value) -> Option<u32> {
    body["pts"]
        .as_u64()
        .filter(|n| *n < MAX_PTS)
        .and_then(|n| u32::try_from(n).ok())
}

/// The device's path; only digits come from the request.
pub fn path(n: u32) -> String {
    format!("/dev/pts/{n}")
}

/// Unix98 pty slaves have the majors 136 to 143 (Linux
/// Documentation/admin-guide/devices.txt).
fn is_pty_slave_major(rdev: u64) -> bool {
    let major = ((rdev >> 8) & 0xfff) | ((rdev >> 32) & !0xfff);
    (136..=143).contains(&major)
}

/// What alpd looked at: a character device, its device number and owner.
#[derive(Debug, Clone, Copy)]
pub struct Seen {
    pub char_device: bool,
    pub rdev: u64,
    pub uid: u32,
}

/// The pty is the screen's: a pty slave owned by the screen's user.
pub fn acceptable(seen: Seen, screen_uid: u32) -> bool {
    seen.char_device && is_pty_slave_major(seen.rdev) && seen.uid == screen_uid
}

/// The uid of `name` in passwd-format text.
pub fn uid_in(passwd: &str, name: &str) -> Option<u32> {
    passwd.lines().find_map(|l| {
        let mut f = l.split(':');
        (f.next()? == name).then_some(())?;
        f.nth(1)?.parse().ok()
    })
}

/// Checks `/dev/pts/N` (without following links) before a shell goes on it.
/// `key` is the route's error key.
pub fn check(n: u32, key: &'static str) -> Result<(), Fail> {
    let bad = || {
        Fail::new(
            key,
            "The terminal window could not be connected. Close it and try again.",
        )
    };
    let screen_uid = fs::read_to_string("/etc/passwd")
        .ok()
        .and_then(|p| uid_in(&p, SCREEN_USER))
        .ok_or_else(bad)?;
    let m = fs::symlink_metadata(path(n)).map_err(|_| bad())?;
    let seen = Seen {
        char_device: m.file_type().is_char_device(),
        rdev: m.rdev(),
        uid: m.uid(),
    };
    if acceptable(seen, screen_uid) {
        Ok(())
    } else {
        eprintln!("alpd: terminal window: pts {n} is not the screen's");
        Err(bad())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Linux's encoding of major/minor (glibc `makedev`).
    fn dev(major: u64, minor: u64) -> u64 {
        ((major & 0xfff) << 8) | ((major & !0xfff) << 32) | (minor & 0xff) | ((minor & !0xff) << 12)
    }

    #[test]
    fn only_a_plain_number_names_a_pty() {
        assert_eq!(pts_of(&json!({"pts": 5})), Some(5));
        assert_eq!(pts_of(&json!({"pts": 0})), Some(0));
        assert_eq!(pts_of(&json!({"pts": "5"})), None);
        assert_eq!(pts_of(&json!({"pts": -1})), None);
        assert_eq!(pts_of(&json!({"pts": 1.5})), None);
        assert_eq!(pts_of(&json!({"pts": 1u64 << 40})), None);
        assert_eq!(pts_of(&json!({})), None);
        assert_eq!(path(12), "/dev/pts/12");
    }

    #[test]
    fn only_the_screens_pty_slave_is_accepted() {
        let ok = Seen {
            char_device: true,
            rdev: dev(136, 3),
            uid: 988,
        };
        assert!(acceptable(ok, 988));
        // Large pty numbers spill into the next majors (up to 143).
        assert!(acceptable(
            Seen {
                rdev: dev(143, 255),
                ..ok
            },
            988
        ));
        assert!(acceptable(
            Seen {
                rdev: dev(136, 300),
                ..ok
            },
            988
        ));
        // Another user's pty (the Terminal user's own, root's).
        assert!(!acceptable(Seen { uid: 58415, ..ok }, 988));
        assert!(!acceptable(Seen { uid: 0, ..ok }, 988));
        // A text console (tty3: major 4) or /dev/ptmx (5:2).
        assert!(!acceptable(
            Seen {
                rdev: dev(4, 3),
                ..ok
            },
            988
        ));
        assert!(!acceptable(
            Seen {
                rdev: dev(5, 2),
                ..ok
            },
            988
        ));
        assert!(!acceptable(
            Seen {
                rdev: dev(144, 0),
                ..ok
            },
            988
        ));
        // Not a character device.
        assert!(!acceptable(
            Seen {
                char_device: false,
                ..ok
            },
            988
        ));
    }

    #[test]
    fn the_screen_users_uid_from_passwd() {
        let p = "root:x:0:0:root:/root:/bin/bash\n\
                 alp-kiosk-old:x:1:1::/:/x\n\
                 alp-kiosk:x:988:988:ALPArchive screen:/run/alp-kiosk:/usr/sbin/nologin\n";
        assert_eq!(uid_in(p, "alp-kiosk"), Some(988));
        assert_eq!(uid_in(p, "root"), Some(0));
        assert_eq!(uid_in(p, "nobody"), None);
        assert_eq!(
            uid_in("alp-kiosk:x:notanumber:1::/:/x\n", "alp-kiosk"),
            None
        );
    }
}
