// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Advanced > Terminal on the native screen (ADR 0047): a shell
//! as the limited user `alp-user` in a window on the screen, with its home
//! on the archive and rootless containers.
//!
//! The screen makes the window's pseudo-terminal and sends its number N;
//! alpd checks the password (live_api.rs), that the archive home is bound
//! ([`alp_live::userhome`]) and the pty ([`crate::live_pty`]), then starts
//! `alp-user-shell@N.service`. The protections live in the system: the
//! user's rights, the unit (read-only system, set-ID programs hidden) and
//! the firewall. The session ends with the console sign-in, on `exit` or
//! when the window closes, after an hour, and when alpd restarts. The
//! user's containers run under its own manager and are not ended here.
//!
//! Only a start alpd asked for can run: alpd writes a one-time ticket just
//! before `systemctl start`, and the unit's first step deletes it (as for
//! the maintenance terminal, ADR 0043 review B1).

use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use alp_live::fail::Fail;
use alp_live::userhome;
use serde_json::{Value, json};

const UNIT_FILE: &str = "/usr/lib/systemd/system/alp-user-shell@.service";
/// The one-time start ticket (root, 0600).
const TICKET: &str = "/run/alp/user-shell.ok";
/// Journal tag of the session's start and end.
const TAG: &str = "alp-user-shell";
const START_SECS: u64 = 15;

static RUNNING: AtomicBool = AtomicBool::new(false);
/// One start or stop at a time.
static TURN: Mutex<()> = Mutex::new(());

/// Offered when the image carries the unit (the installed version).
pub fn available() -> bool {
    Path::new(UNIT_FILE).exists()
}

/// `user_shell` in the state: whether a session runs and whether the
/// archive is open for it (the screen says why it cannot open otherwise).
pub fn state_json() -> Value {
    let space = if available() { userhome::space() } else { None };
    json!({
        "state": if RUNNING.load(Ordering::SeqCst) { "running" } else { "off" },
        "archive": space.is_some(),
        // The home's use and its size limit (ADR 0047), while it is there.
        "space": space.map(|(used, limit)| json!({"used": used, "limit": limit})),
    })
}

/// The unit of the session on `/dev/pts/<pts>`.
pub fn unit_name(pts: u32) -> String {
    format!("alp-user-shell@{pts}.service")
}

/// At alpd's start: a session of an earlier alpd has no console sign-in.
pub fn end_leftover() {
    if !available() {
        return;
    }
    let _ = fs::remove_file(TICKET);
    if any_active() {
        eprintln!("alpd: terminal: ended a session left by an earlier alpd");
        stop_all();
        note("Terminal session ended");
    }
}

/// `user-shell/start`, after alpd checked the console sign-in and the
/// password: start the shell on the screen's pty `pts`.
/// `signed_in` tells the watcher whether the console is still signed in.
pub fn start(pts: u32, signed_in: impl Fn() -> bool + Send + 'static) -> Result<(), Fail> {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if RUNNING.load(Ordering::SeqCst) || any_active() {
        return Err(Fail::new(
            "user_shell.running",
            "The Terminal is already open.",
        ));
    }
    // The archive cannot close between this check and the start (review
    // S4; a lock shared with alpctl, which closes it): the closing waits
    // for the start, then ends the session with everything else of the
    // user.
    let _home = userhome::gate();
    if !userhome::is_open() {
        return Err(Fail::new(
            "user_shell.no_archive",
            "The Terminal keeps your own files on an archive disk prepared by ALP-OS, so it opens only while that disk is open. It works after you install ALP-OS, or with a disk ALP-OS erased for your archive, but not with a photo folder on another disk.",
        ));
    }
    crate::live_pty::check(pts, "user_shell.pty")?;
    let unit = unit_name(pts);
    let failed = || {
        stop_all();
        Fail::new("user_shell.failed", "The Terminal could not start.")
    };
    if let Err(e) = write_ticket() {
        eprintln!("alpd: terminal: start ticket: {}", e.kind());
        return Err(failed());
    }
    let started = run_bounded("systemctl", &["start", &unit], START_SECS);
    let _ = fs::remove_file(TICKET);
    if !started || !unit_active(&unit) {
        eprintln!("alpd: terminal: the session did not start");
        return Err(failed());
    }
    RUNNING.store(true, Ordering::SeqCst);
    note("Terminal session started");
    std::thread::spawn(move || watch(&unit, signed_in));
    Ok(())
}

/// `user-shell/stop` and the console lock: end the session, if any.
pub fn stop() {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if RUNNING.load(Ordering::SeqCst) || any_active() {
        stop_all();
    }
}

fn watch(unit: &str, signed_in: impl Fn() -> bool) {
    loop {
        std::thread::sleep(Duration::from_secs(2));
        if !unit_active(unit) {
            break;
        }
        if !signed_in() {
            eprintln!("alpd: terminal: the console locked, ending the session");
            stop();
            break;
        }
    }
    // Never leave a session nobody watches.
    while any_active() {
        stop_all();
        if any_active() {
            std::thread::sleep(Duration::from_secs(2));
        }
    }
    RUNNING.store(false, Ordering::SeqCst);
    note("Terminal session ended");
}

fn write_ticket() -> std::io::Result<()> {
    let _ = fs::remove_file(TICKET);
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(TICKET)?;
    f.write_all(b"1\n")?;
    f.sync_all()
}

fn stop_all() {
    if !run_bounded("systemctl", &["stop", userhome::SESSIONS], START_SECS) {
        let _ = run_bounded(
            "systemctl",
            &["kill", "--signal=SIGKILL", userhome::SESSIONS],
            5,
        );
    }
}

fn unit_active(unit: &str) -> bool {
    run_bounded("systemctl", &["is-active", "--quiet", unit], 5)
}

fn any_active() -> bool {
    run_bounded(
        "systemctl",
        &["is-active", "--quiet", userhome::SESSIONS],
        5,
    )
}

fn note(msg: &str) {
    let _ = run_bounded("logger", &["-t", TAG, "--", msg], 5);
}

/// Run a command for at most `secs`; true when it ended well in time.
fn run_bounded(cmd: &str, args: &[&str], secs: u64) -> bool {
    let Ok(mut child) = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let t = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return s.success(),
            Ok(None) if t.elapsed() < Duration::from_secs(secs) => {
                std::thread::sleep(Duration::from_millis(100));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_is_named_after_the_pty() {
        assert_eq!(unit_name(3), "alp-user-shell@3.service");
        assert!(glob_matches(userhome::SESSIONS, &unit_name(3)));
    }

    /// The `systemctl` pattern covers every instance.
    fn glob_matches(pattern: &str, name: &str) -> bool {
        let (a, b) = pattern.split_once('*').unwrap();
        name.starts_with(a) && name.ends_with(b)
    }

    #[test]
    fn the_state_is_off_without_a_session() {
        let v = state_json();
        assert_eq!(v["state"], "off");
        assert_eq!(v["archive"], false);
    }

    #[test]
    fn the_unit_file_starts_only_with_the_ticket_and_on_the_pty() {
        let unit = include_str!("../../../image/units/alp-user-shell@.service");
        assert!(unit.contains(&format!("ExecStartPre=+/usr/bin/rm {TICKET}")));
        assert!(unit.contains("TTYPath=/dev/pts/%i"));
        assert!(unit.contains("User=alp-user"));
        assert!(unit.contains(&format!("ConditionPathIsMountPoint={}", userhome::HOME)));
    }
}
