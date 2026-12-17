// SPDX-License-Identifier: AGPL-3.0-or-later
//! The home of the Terminal's limited user `alp-user` on the archive
//! (ADR 0047): the folder `alp-user` in the pool subvolume `@apps`
//! (docs/contracts/disk-layout.md: application data), bound at [`HOME`]
//! while the pool is open. Then the user's own systemd manager starts, which
//! runs the containers the user set up; it is stopped again, with any
//! Terminal session, before the home is unbound and the pool closes.
//!
//! Everything here is best effort for the archive: a home that cannot be
//! made or bound never stops the photos from opening; the Terminal then
//! says the archive is not open for it.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

/// The user's home: a bind of `@apps/alp-user` (owner 58415, 0700).
pub const HOME: &str = "/var/home/alp-user";
/// `alp-user` (image/extra/usr/lib/sysusers.d/alp-user.conf).
pub const UID: u32 = 58415;
/// The pool subvolume for application data.
pub const SUBVOLUME: &str = "@apps";
/// The user's manager (image/units/user@58415.service.d).
pub const MANAGER: &str = "user@58415.service";
/// Every Terminal session of the user (`systemctl` pattern).
pub const SESSIONS: &str = "alp-user-shell@*.service";

/// The folder in the pool's top level `top`.
pub fn source(top: &str) -> String {
    format!("{top}/{SUBVOLUME}/alp-user")
}

fn run(cmd: &str, args: &[&str]) -> Result<(), String> {
    let out = Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| format!("{cmd}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{cmd}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// Is the home bound (the archive open for the Terminal)?
pub fn is_open() -> bool {
    run("mountpoint", &["-q", HOME]).is_ok()
}

/// After the pool opened in full (writable) at `top`: make the folder if
/// needed, bind it, write the user's container settings (as the user) and
/// start the user's manager. Never fails the archive: problems are logged.
pub fn show(top: &str) {
    if let Err(e) = show_inner(top) {
        eprintln!("alp-live: the Terminal user's home is not available: {e}");
    }
}

fn show_inner(top: &str) -> Result<(), String> {
    if !is_open() {
        let apps = format!("{top}/{SUBVOLUME}");
        if !Path::new(&apps).is_dir() {
            run("btrfs", &["subvolume", "create", &apps])?;
        }
        // Root's, passable: only the user's own folder below is theirs.
        fs::set_permissions(&apps, fs::Permissions::from_mode(0o711)).map_err(|e| e.to_string())?;
        let src = source(top);
        if !Path::new(&src).is_dir() {
            fs::create_dir(&src).map_err(|e| e.to_string())?;
        }
        std::os::unix::fs::chown(&src, Some(UID), Some(UID)).map_err(|e| e.to_string())?;
        fs::set_permissions(&src, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
        fs::create_dir_all(HOME).map_err(|e| e.to_string())?;
        run("mount", &["--bind", &src, HOME])?;
    }
    // As the user itself, never as root inside the user's home.
    let uid = UID.to_string();
    run(
        "setpriv",
        &[
            "--reuid",
            &uid,
            "--regid",
            &uid,
            "--clear-groups",
            "--reset-env",
            "/usr/lib/alp/alp-user-prepare",
        ],
    )?;
    run("systemctl", &["start", "--no-block", MANAGER])
}

/// Before the pool closes: end the user's sessions and services, then
/// unbind the home. An error here (the home still busy) is passed on, so
/// the pool is not pulled from under running programs.
pub fn hide() -> Result<(), String> {
    if !Path::new(HOME).exists() {
        return Ok(());
    }
    let _ = run("systemctl", &["stop", SESSIONS, MANAGER]);
    if is_open() {
        run("umount", &[HOME])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_home_is_in_the_apps_subvolume() {
        assert_eq!(source("/run/alp/pool"), "/run/alp/pool/@apps/alp-user");
        assert!(HOME.starts_with("/var/home/"));
        assert_eq!(MANAGER, format!("user@{UID}.service"));
    }

    #[test]
    fn the_uid_matches_the_image() {
        let sysusers = include_str!("../../../image/extra/usr/lib/sysusers.d/alp-user.conf");
        assert!(sysusers.lines().any(|l| l
            == format!("u alp-user {UID}:{UID} \"ALPArchive Terminal user\" {HOME} /bin/bash")));
        let dropin = include_str!("../../../image/units/user@58415.service.d/50-alp-user.conf");
        assert!(dropin.contains(&format!("ConditionPathIsMountPoint={HOME}")));
    }
}
