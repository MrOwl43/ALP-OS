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
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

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
/// The ids of the user's containers (image/extra/etc/subuid, subgid).
const SUB_IDS: std::ops::RangeInclusive<u32> = 200_000..=265_535;

/// The lock file of [`gate`] (alpd's runtime folder, root only).
const GATE_FILE: &str = "/run/alp/userhome.lock";

/// One change at a time (review S4): binding and unbinding the home (the
/// archive opening and closing) and the start of a Terminal session, which
/// also starts the user's manager. A session can then never start while
/// the archive closes (it would start the manager again and keep the home
/// busy): once the closing is through, the home is gone and the start is
/// refused. A lock on a file, not in memory: the archive opens and closes
/// in `alpctl` (its unit, the shutdown) while alpd starts the Terminal.
pub struct Gate {
    _file: Option<fs::File>,
}

/// Waits for and takes the lock; it ends when the returned value is
/// dropped. Without alpd's runtime folder (a test) there is no lock.
pub fn gate() -> Gate {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(GATE_FILE);
    match file {
        Ok(f) => match f.lock() {
            Ok(()) => Gate { _file: Some(f) },
            Err(e) => {
                eprintln!("alp-live: the Terminal home's lock: {e}");
                Gate { _file: None }
            }
        },
        Err(e) => {
            if Path::new("/run/alp").is_dir() {
                eprintln!("alp-live: the Terminal home's lock: {e}");
            }
            Gate { _file: None }
        }
    }
}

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
/// needed, bind it and start the user's manager (its first step writes the
/// user's container settings, as the user). Never fails the archive:
/// problems are logged.
pub fn show(top: &str) {
    let _gate = gate();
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
    run("systemctl", &["start", "--no-block", MANAGER])
}

/// Before the pool closes: end the user's sessions and services, make sure
/// none of its processes is left, then unbind the home. Never fails the
/// closing of the archive (review S4): what goes wrong is logged, what is
/// left is killed, and the unbinding is tried again; as a last resort the
/// home is detached, and the pool's own unmount decides.
pub fn hide() {
    let _gate = gate();
    if !Path::new(HOME).exists() {
        return;
    }
    if let Err(e) = run("systemctl", &["stop", SESSIONS, MANAGER]) {
        eprintln!("alp-live: the Terminal user's services did not stop: {e}");
    }
    for _ in 0..5 {
        let left = kill_leftovers();
        if left > 0 {
            eprintln!("alp-live: killed {left} leftover processes of the Terminal user");
            std::thread::sleep(Duration::from_millis(500));
        }
        if !is_open() {
            return;
        }
        match run("umount", &[HOME]) {
            Ok(()) => return,
            Err(e) => eprintln!("alp-live: the Terminal user's home is busy: {e}"),
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    if let Err(e) = run("umount", &["--lazy", HOME]) {
        eprintln!("alp-live: the Terminal user's home could not be detached: {e}");
    }
}

/// Is this uid the user's or one of its containers'?
fn is_users(uid: u32) -> bool {
    uid == UID || SUB_IDS.contains(&uid)
}

/// Any of the real, effective, saved and file-system uids of a process
/// (`Uid:` in /proc/PID/status) is the user's or a container's.
fn status_is_users(status: &str) -> bool {
    status
        .lines()
        .find_map(|l| l.strip_prefix("Uid:"))
        .is_some_and(|ids| {
            ids.split_whitespace()
                .filter_map(|u| u.parse().ok())
                .any(is_users)
        })
}

/// Kills (SIGKILL) every process of the user and its containers, wherever
/// it runs; returns how many there were.
fn kill_leftovers() -> usize {
    let Ok(dir) = fs::read_dir("/proc") else {
        return 0;
    };
    let pids: Vec<String> = dir
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        .filter(|p| {
            fs::read_to_string(format!("/proc/{p}/status")).is_ok_and(|s| status_is_users(&s))
        })
        .collect();
    if !pids.is_empty() {
        let mut args = vec!["-KILL", "--"];
        args.extend(pids.iter().map(String::as_str));
        let _ = run("kill", &args);
    }
    pids.len()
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
        // The container ids: /etc/subuid and /etc/subgid.
        for f in [
            include_str!("../../../image/extra/etc/subuid"),
            include_str!("../../../image/extra/etc/subgid"),
        ] {
            let (start, count) = (SUB_IDS.start(), SUB_IDS.end() - SUB_IDS.start() + 1);
            assert!(f.lines().any(|l| l == format!("alp-user:{start}:{count}")));
        }
    }

    #[test]
    fn leftovers_are_the_users_and_its_containers_processes() {
        let status =
            |ids: &str| format!("Name:\tbash\nUmask:\t0077\nUid:\t{ids}\nGid:\t0\t0\t0\t0\n");
        assert!(status_is_users(&status("58415\t58415\t58415\t58415")));
        assert!(status_is_users(&status("200000\t200000\t200000\t200000")));
        assert!(status_is_users(&status("265535\t265535\t265535\t265535")));
        // A set-uid program started by the user still counts.
        assert!(status_is_users(&status("58415\t0\t0\t0")));
        assert!(!status_is_users(&status("0\t0\t0\t0")));
        assert!(!status_is_users(&status("58414\t58414\t58414\t58414")));
        assert!(!status_is_users(&status("265536\t265536\t265536\t265536")));
        assert!(!status_is_users(&status("199999\t199999\t199999\t199999")));
        assert!(!status_is_users("Name:\tx\n"));
    }
}
