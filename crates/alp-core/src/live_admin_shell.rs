// SPDX-License-Identifier: AGPL-3.0-or-later
//! The maintenance terminal (ADR 0043): a shell as the maintenance user
//! `admin` on its own text console (tty3), opened from the screen with
//! Ctrl+Alt+Shift+T after the ALP-OS Password. Root actions go through
//! `sudo`, which asks the password again (docs/security/admin-account.md).
//!
//! alpd checks the password (live_api.rs), starts and stops
//! `alp-admin-shell.service`, and switches the screen to tty3 and back with
//! logind. The session ends with the console sign-in, after the "Lock
//! after" time without typing on tty3, on `exit`, and after an hour
//! (`RuntimeMaxSec=`). Every start and end is an event and a journal line.
//!
//! Only a start alpd asked for can run (review B1): alpd writes a one-time
//! ticket just before `systemctl start`, and the unit's first step deletes
//! it; a start without one (a restart through `PartOf=`, anyone's
//! `systemctl start`) fails. A session left by an earlier alpd is ended
//! when alpd starts ([`end_leftover`]).

use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use alp_live::events;
use alp_live::fail::Fail;
use serde_json::{Value, json};

pub const UNIT: &str = "alp-admin-shell.service";
const UNIT_FILE: &str = "/usr/lib/systemd/system/alp-admin-shell.service";
/// The one-time start ticket (root, 0600); the unit's `ExecStartPre=`
/// removes it and fails without it.
const TICKET: &str = "/run/alp/admin-shell.ok";
/// The session's text console (the unit's `TTYPath=`).
const TTY: &str = "/dev/tty3";
const VT: &str = "3";
/// The screen's console (alp-screen.service / alp-kiosk.service).
const SCREEN_VT: &str = "1";
/// Which console is in front (`tty3`).
const ACTIVE: &str = "/sys/class/tty/tty0/active";
/// Journal tag of the session's start and end (and its command lines).
const TAG: &str = "alp-admin-shell";
const START_SECS: u64 = 15;
/// Input on tty3 this recent counts as use of the console. The kernel
/// moves the access time in 8-second steps.
const IN_USE: Duration = Duration::from_secs(20);

static RUNNING: AtomicBool = AtomicBool::new(false);
/// One start or stop at a time.
static TURN: Mutex<()> = Mutex::new(());

/// Offered when the image carries the unit (both profiles do).
pub fn available() -> bool {
    Path::new(UNIT_FILE).exists()
}

/// At alpd's start, before it serves: a session of an earlier alpd has no
/// console sign-in and no watcher, so it ends, and the screen comes back.
pub fn end_leftover() {
    if !available() {
        return;
    }
    let _ = fs::remove_file(TICKET);
    let was_active = unit_active();
    // Always: a unit still "activating" is not active yet (round 2 note).
    stop_unit();
    if was_active {
        eprintln!("alpd: admin shell: ended a session left by an earlier alpd");
        record("stopped");
    }
    if active_vt().as_deref() == Some("tty3") {
        let _ = switch_to(SCREEN_VT);
    }
}

/// `admin_shell` in the state.
pub fn state_json() -> Value {
    json!({"state": if RUNNING.load(Ordering::SeqCst) { "running" } else { "off" }})
}

/// What the watcher does next.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// The console is signed out, or tty3 saw no typing for the lock time.
    End,
    /// Someone types on tty3: keep the console signed in.
    InUse,
    Wait,
}

/// `typed_ago`: time since the last input on tty3 (or since the start).
pub fn next_step(signed_in: bool, typed_ago: Duration, lock_after: Duration) -> Step {
    if !signed_in || typed_ago >= lock_after {
        Step::End
    } else if typed_ago < IN_USE {
        Step::InUse
    } else {
        Step::Wait
    }
}

/// Hooks into the console sign-in, called every two seconds while the
/// session runs.
pub struct Console {
    pub signed_in: Box<dyn Fn() -> bool + Send>,
    /// Typing on tty3 is use of the console (its idle timer starts again).
    pub in_use: Box<dyn Fn() + Send>,
    pub lock_after: Box<dyn Fn() -> Duration + Send>,
}

/// `admin-shell/start`, after alpd checked the console sign-in and the
/// password: start the unit and bring tty3 to the front.
pub fn start(console: Console) -> Result<(), Fail> {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if RUNNING.load(Ordering::SeqCst) || unit_active() {
        return Err(Fail::new(
            "admin_shell.running",
            "The maintenance terminal is already open (Ctrl+Alt+F3).",
        ));
    }
    let failed = || {
        Fail::new(
            "admin_shell.failed",
            "The maintenance terminal could not start.",
        )
    };
    if let Err(e) = write_ticket() {
        eprintln!("alpd: admin shell: start ticket: {}", e.kind());
        return Err(failed());
    }
    let started = run_bounded("systemctl", &["start", UNIT], START_SECS);
    // Used by the unit, or never to be used.
    let _ = fs::remove_file(TICKET);
    if !started || !unit_active() {
        eprintln!("alpd: admin shell: the unit did not start");
        stop_unit();
        return Err(failed());
    }
    if !switch_to(VT) {
        eprintln!("alpd: admin shell: could not switch to tty3");
        stop_unit();
        return Err(failed());
    }
    RUNNING.store(true, Ordering::SeqCst);
    record("started");
    let since = Instant::now();
    std::thread::spawn(move || watch(&console, since));
    Ok(())
}

/// `admin-shell/stop` and the console lock: end the session, if any.
pub fn stop() {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if RUNNING.load(Ordering::SeqCst) || unit_active() {
        stop_unit();
    }
}

fn watch(c: &Console, started: Instant) {
    loop {
        std::thread::sleep(Duration::from_secs(2));
        if !unit_active() {
            break;
        }
        match next_step((c.signed_in)(), typed_ago(started), (c.lock_after)()) {
            Step::End => {
                eprintln!("alpd: admin shell: console locked or no typing, ending the session");
                break;
            }
            Step::InUse => (c.in_use)(),
            Step::Wait => {}
        }
    }
    // Never leave a session nobody watches: try until it is gone (outside
    // TURN, so a console lock never waits on this). RUNNING stays set
    // meanwhile, so no new session can start.
    while unit_active() {
        stop_unit();
        if unit_active() {
            eprintln!("alpd: admin shell: the session did not stop, trying again");
            std::thread::sleep(Duration::from_secs(2));
        }
    }
    // The end under TURN: a new start cannot slip in between and be
    // switched away from (review S6).
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    RUNNING.store(false, Ordering::SeqCst);
    if active_vt().as_deref() == Some("tty3") {
        let _ = switch_to(SCREEN_VT);
    }
    record("stopped");
}

/// The one-time start ticket: root only, created fresh.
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

/// Time since the last input on tty3, never more than since the start (an
/// old access time from before the session does not count). Fails safe:
/// an unreadable time counts as no typing since the start.
fn typed_ago(started: Instant) -> Duration {
    let since_start = started.elapsed();
    let since_input = fs::metadata(TTY)
        .and_then(|m| m.accessed())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .unwrap_or(Duration::MAX);
    since_input.min(since_start)
}

fn active_vt() -> Option<String> {
    fs::read_to_string(ACTIVE)
        .ok()
        .map(|s| s.trim().to_string())
}

/// logind switches seat0's console (root only; no new package).
fn switch_to(vt: &str) -> bool {
    run_bounded(
        "busctl",
        &[
            "call",
            "org.freedesktop.login1",
            "/org/freedesktop/login1/seat/seat0",
            "org.freedesktop.login1.Seat",
            "SwitchTo",
            "u",
            vt,
        ],
        5,
    )
}

fn stop_unit() {
    if !run_bounded("systemctl", &["stop", UNIT], START_SECS) {
        let _ = run_bounded("systemctl", &["kill", "--signal=SIGKILL", UNIT], 5);
    }
}

fn unit_active() -> bool {
    run_bounded("systemctl", &["is-active", "--quiet", UNIT], 5)
}

/// An event (alpd's log and an `ALP-EVENT` journal line) and a line under
/// the session's own tag.
fn record(result: &'static str) {
    events::record(events::Event {
        at: events::now(),
        kind: "admin_shell",
        disk: String::new(),
        size_bytes: 0,
        mode: None,
        fs: None,
        result,
        code: None,
    });
    let msg = format!("maintenance terminal {result}");
    let _ = run_bounded("logger", &["-t", TAG, "--", &msg], 5);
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

    const LOCK: Duration = Duration::from_secs(300);

    #[test]
    fn a_locked_console_ends_the_session() {
        assert_eq!(next_step(false, Duration::ZERO, LOCK), Step::End);
    }

    #[test]
    fn no_typing_for_the_lock_time_ends_it() {
        assert_eq!(next_step(true, LOCK, LOCK), Step::End);
        assert_eq!(next_step(true, LOCK * 2, LOCK), Step::End);
    }

    #[test]
    fn recent_typing_is_use_of_the_console() {
        assert_eq!(next_step(true, Duration::from_secs(9), LOCK), Step::InUse);
        assert_eq!(next_step(true, Duration::from_secs(60), LOCK), Step::Wait);
    }

    #[test]
    fn a_short_lock_time_still_ends_first() {
        let short = Duration::from_secs(10);
        assert_eq!(next_step(true, Duration::from_secs(12), short), Step::End);
    }

    #[test]
    fn the_time_since_typing_never_exceeds_the_session() {
        // No tty3 here (or an old access time): bounded by the start.
        let t = typed_ago(Instant::now());
        assert!(t < Duration::from_secs(1), "{t:?}");
    }

    #[test]
    fn the_state_is_off_without_a_session() {
        assert_eq!(state_json().to_string(), r#"{"state":"off"}"#);
    }
}
