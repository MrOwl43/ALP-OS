// SPDX-License-Identifier: AGPL-3.0-or-later
//! The maintenance terminal (ADR 0043, ADR 0047): a shell as the
//! maintenance user `admin` in a window on the screen, opened with
//! Ctrl+Alt+Shift+T after the ALP-OS Password. Root actions go through
//! `sudo`, which asks the password again (docs/security/admin-account.md).
//!
//! The screen makes the window's pseudo-terminal and sends its number N;
//! alpd checks the password (live_api.rs) and the pty ([`crate::live_pty`]),
//! then starts and stops `alp-admin-shell@N.service`, which runs bash on
//! `/dev/pts/N`. (Until 0.2.92 it ran on tty3 and the screen switched
//! there; Ctrl+Alt+F3 from the screen never came back, ADR 0047.) The
//! session ends with the console sign-in, after the "Lock after" time
//! without typing, on `exit` or when the window closes, and after an hour
//! (`RuntimeMaxSec=`). Every start and end is an event and a journal line.
//!
//! Only a start alpd asked for can run (review B1): alpd writes a one-time
//! ticket just before `systemctl start`, and the unit's first step deletes
//! it; a start without one (a restart through `PartOf=`, anyone's
//! `systemctl start`) fails. A session left by an earlier alpd is ended
//! when alpd starts ([`end_leftover`]).
//!
//! The lasting record (owner decision 2026-12-15, ADR 0043): every opening
//! and closing is a line in `/var/lib/alp/live/admin-shell.log` on the
//! stick (root, 0600, appended and synced), UTC time and a fixed reason,
//! never anything typed. It stands in for the audit ledger until that
//! exists (spec block 6; `LedgerEvent::AdminShellOpened` / `Closed`). No
//! opening without its line: when the line cannot be written, the
//! terminal does not open.

use std::fs;
use std::io::{Read, Seek, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use alp_live::archive::{self, STATE_DIR};
use alp_live::events;
use alp_live::fail::Fail;
use serde_json::{Value, json};

use crate::live_api::{bounded, journal, unit_ended};

/// Every session's unit (`systemctl` patterns).
pub const UNITS: &str = "alp-admin-shell@*.service";
const UNIT_FILE: &str = "/usr/lib/systemd/system/alp-admin-shell@.service";
/// The one-time start ticket (root, 0600); the unit's `ExecStartPre=`
/// removes it and fails without it.
const TICKET: &str = "/run/alp/admin-shell.ok";
/// Journal tag of the session's start and end (and its command lines).
const TAG: &str = "alp-admin-shell";
const START_SECS: u64 = 15;
/// Input on the session's pty this recent counts as use of the console. The kernel
/// moves the access time in 8-second steps.
const IN_USE: Duration = Duration::from_secs(20);

/// Why the session ended, when something other than the watcher ended it.
static WHY: Mutex<Option<&'static str>> = Mutex::new(None);
static RUNNING: AtomicBool = AtomicBool::new(false);
/// The pty number of the running session (its unit's instance).
static CURRENT: Mutex<Option<u32>> = Mutex::new(None);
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
    let was_active = any_active();
    // Always: a unit still "activating" is not active yet (round 2 note).
    stop_all();
    if was_active && !unit_ended(UNITS) {
        // Not ended yet: written down only once it has (audit K001-02).
        eprintln!("alpd: admin shell: a session of an earlier alpd does not stop, trying again");
        std::thread::spawn(|| {
            while !unit_ended(UNITS) {
                std::thread::sleep(Duration::from_secs(2));
                // Under TURN: never the session of a start made meanwhile.
                let _turn = TURN
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if RUNNING.load(Ordering::SeqCst) {
                    return;
                }
                stop_all();
            }
            record_end("left by an earlier alpd");
        });
    } else if was_active {
        eprintln!("alpd: admin shell: ended a session left by an earlier alpd");
        record_end("left by an earlier alpd");
    } else {
        match last_part(Path::new(&log_file())) {
            // The earlier alpd stopped with the session (PartOf=) before it
            // could write the end.
            Ok(t) if ends_open(&t) => record_end("ended with alpd"),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => eprintln!("alpd: admin shell: lasting record not read: {e}"),
        }
    }
}

/// The end of the lasting record: it only grows, and one line is short.
fn last_part(path: &Path) -> std::io::Result<String> {
    const TAIL: u64 = 4096;
    let mut f = fs::File::open(path)?;
    let len = f.metadata()?.len();
    f.seek(std::io::SeekFrom::Start(len.saturating_sub(TAIL)))?;
    let mut b = Vec::new();
    f.take(TAIL).read_to_end(&mut b)?;
    Ok(String::from_utf8_lossy(&b).into_owned())
}

/// `admin_shell` in the state.
pub fn state_json() -> Value {
    json!({"state": if RUNNING.load(Ordering::SeqCst) { "running" } else { "off" }})
}

/// What the watcher does next.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// The console is signed out, or the pty saw no typing for the lock time.
    End,
    /// Someone types in the window: keep the console signed in.
    InUse,
    Wait,
}

/// `typed_ago`: time since the last input on the pty (or since the start).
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
    /// Typing in the window is use of the console (its idle timer starts again).
    pub in_use: Box<dyn Fn() + Send>,
    pub lock_after: Box<dyn Fn() -> Duration + Send>,
}

/// `admin-shell/start`, after alpd checked the console sign-in and the
/// password: start the unit on the screen's pty `pts` (checked here).
pub fn start(console: Console, pts: u32) -> Result<(), Fail> {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if RUNNING.load(Ordering::SeqCst) || any_active() {
        return Err(Fail::new(
            "admin_shell.running",
            "The maintenance terminal is already open (Ctrl+Alt+Shift+T shows it).",
        ));
    }
    crate::live_pty::check(pts, "admin_shell.pty")?;
    let failed = || {
        Fail::new(
            "admin_shell.failed",
            "The maintenance terminal could not start.",
        )
    };
    // The lasting record first: no opening without its line.
    if let Err(e) = keep_line("opened", "ALP-OS Password checked") {
        eprintln!("alpd: admin shell: lasting record not written, not opening: {e}");
        return Err(failed());
    }
    let unit = unit_name(pts);
    let failed_start = |what: &str| {
        eprintln!("alpd: admin shell: {what}");
        // A half-written start ticket is never left behind.
        let _ = fs::remove_file(TICKET);
        stop_all();
        record_end("did not start");
        failed()
    };
    if let Err(e) = write_ticket() {
        return Err(failed_start(&format!("start ticket: {}", e.kind())));
    }
    let started = bounded("systemctl", &["start", &unit], START_SECS);
    // Used by the unit, or never to be used.
    let _ = fs::remove_file(TICKET);
    if !started || !unit_active(&unit) {
        return Err(failed_start("the unit did not start"));
    }
    *lock_why() = None;
    *lock_current() = Some(pts);
    RUNNING.store(true, Ordering::SeqCst);
    let since = Instant::now();
    std::thread::spawn(move || watch(&console, &unit, pts, since));
    // Watched first: writing it down can take seconds (audit K001-09).
    record_event("started");
    Ok(())
}

/// The unit of the session on `/dev/pts/<pts>`.
pub fn unit_name(pts: u32) -> String {
    format!("alp-admin-shell@{pts}.service")
}

fn lock_current() -> std::sync::MutexGuard<'static, Option<u32>> {
    CURRENT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `admin-shell/stop` and the console lock: end the session, if any.
/// `why` goes into the lasting record.
pub fn stop(why: &'static str) {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if RUNNING.load(Ordering::SeqCst) || any_active() {
        lock_why().get_or_insert(why);
        stop_all();
    }
}

fn lock_why() -> std::sync::MutexGuard<'static, Option<&'static str>> {
    WHY.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn watch(c: &Console, unit: &str, pts: u32, started: Instant) {
    let mut why = "exit or the one-hour limit";
    let tty = crate::live_pty::path(pts);
    loop {
        std::thread::sleep(Duration::from_secs(2));
        if unit_ended(unit) {
            break;
        }
        let signed_in = (c.signed_in)();
        match next_step(signed_in, typed_ago(&tty, started), (c.lock_after)()) {
            Step::End => {
                eprintln!("alpd: admin shell: console locked or no typing, ending the session");
                why = if signed_in {
                    "no typing"
                } else {
                    "screen locked"
                };
                break;
            }
            Step::InUse => (c.in_use)(),
            Step::Wait => {}
        }
    }
    // Never leave a session nobody watches: try until it is gone (outside
    // TURN, so a console lock never waits on this). RUNNING stays set
    // meanwhile, so no new session can start.
    // Once at least, whatever the questions above answered: a question that
    // timed out is not the same as a unit that has ended (audit K001-01).
    stop_all();
    while !unit_ended(UNITS) {
        stop_all();
        if !unit_ended(UNITS) {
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
    *lock_current() = None;
    let why = lock_why().take().unwrap_or(why);
    record_end(why);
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

/// Time since the last input on the session's pty `tty`, never more than
/// since the start (an old access time from before the session does not
/// count). The kernel moves a tty's access time when it is read (rounded
/// to 8 seconds). Fails safe: an unreadable time counts as no typing since
/// the start.
fn typed_ago(tty: &str, started: Instant) -> Duration {
    let since_start = started.elapsed();
    let since_input = fs::metadata(tty)
        .and_then(|m| m.accessed())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .unwrap_or(Duration::MAX);
    since_input.min(since_start)
}

/// Stops every session unit (a pattern matches the loaded ones).
fn stop_all() {
    if !bounded("systemctl", &["stop", UNITS], START_SECS) {
        let _ = bounded("systemctl", &["kill", "--signal=SIGKILL", UNITS], 5);
    }
}

fn unit_active(unit: &str) -> bool {
    bounded("systemctl", &["is-active", "--quiet", unit], 5)
}

/// Is a session open, or starting?
pub fn active() -> bool {
    RUNNING.load(Ordering::SeqCst) || available() && any_active()
}

/// Is somebody signed in at a text console (the maintenance login on tty2,
/// ADR 0043)? That login can become root like the terminal here.
pub fn at_a_console() -> bool {
    std::fs::read_dir("/run/systemd/sessions")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .any(|s| console_login(&s))
}

/// One of logind's session files: `KEY=value` lines. The screen itself is on
/// tty1; a login that is only asked for has no session yet.
fn console_login(session: &str) -> bool {
    let is = |k: &str| {
        session
            .lines()
            .find_map(|l| l.strip_prefix(k)?.strip_prefix('='))
    };
    is("CLASS").is_none_or(|c| c.starts_with("user"))
        && is("STATE") != Some("closing")
        && is("TTY").is_some_and(|t| t.starts_with("tty") && t != "tty1")
}

/// Any session unit active (or starting).
fn any_active() -> bool {
    bounded("systemctl", &["is-active", "--quiet", UNITS], 5)
}

/// The end in every record: the lasting line, the event and the journal.
fn record_end(why: &'static str) {
    if let Err(e) = keep_line("closed", why) {
        eprintln!("alpd: admin shell: lasting record not written: {e}");
    }
    record_event("stopped");
}

/// The lasting record's file on the stick.
pub fn log_file() -> String {
    format!("{STATE_DIR}/live/admin-shell.log")
}

/// One line of the lasting record on the stick, only when the stick's own
/// storage is mounted there (never a file on the read-only system).
fn keep_line(what: &'static str, why: &'static str) -> Result<(), String> {
    archive::state_ready()?;
    append_line(Path::new(&log_file()), &log_line(events::now(), what, why))
        .map_err(|e| e.to_string())
}

/// The record's last line is an opening with no closing after it.
fn ends_open(text: &str) -> bool {
    text.lines()
        .last()
        .is_some_and(|l| l.split(' ').nth(1) == Some("opened"))
}

/// `2026-12-15T10:00:00Z opened ALP-OS Password checked`. Only fixed words:
/// nothing typed, never the password.
fn log_line(unix: u64, what: &'static str, why: &'static str) -> String {
    format!("{} {what} {why}\n", utc_text(unix))
}

/// Append one line (root, 0600, synced to disk). The file only grows:
/// never truncated or rewritten here.
fn append_line(path: &Path, line: &str) -> std::io::Result<()> {
    let new = !path.exists();
    let mut f = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)?;
    f.set_permissions(fs::Permissions::from_mode(0o600))?;
    f.write_all(line.as_bytes())?;
    f.sync_all()?;
    if new && let Some(dir) = path.parent() {
        fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// Seconds since 1970 as `YYYY-MM-DDTHH:MM:SSZ` (the civil-date algorithm,
/// March-based years, as `immich::unix_of_iso` uses the other way round).
fn utc_text(unix: u64) -> String {
    let days = unix / 86_400;
    let secs = unix % 86_400;
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + u64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// An event (alpd's log and an `ALP-EVENT` journal line) and a line under
/// the session's own tag.
fn record_event(result: &'static str) {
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
    journal(TAG, format!("maintenance terminal {result}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCK: Duration = Duration::from_secs(300);

    #[test]
    fn a_login_at_a_text_console_is_seen() {
        let s = |tty: &str, class: &str, state: &str| {
            format!(
                "# This is private data.\nUID=1000\nUSER=admin\nSTATE={state}\nCLASS={class}\nTTY={tty}\n"
            )
        };
        assert!(console_login(&s("tty2", "user", "active")));
        assert!(console_login(&s("tty2", "user-early", "online")));
        // The screen itself, a service's own session, one that ended.
        assert!(!console_login(&s("tty1", "user", "active")));
        assert!(!console_login(&s("tty2", "manager", "active")));
        assert!(!console_login(&s("tty2", "user", "closing")));
        assert!(!console_login("UID=1000\nCLASS=user\n"));
    }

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
        // No such pty here (or an old access time): bounded by the start.
        let t = typed_ago("/dev/pts/999999", Instant::now());
        assert!(t < Duration::from_secs(1), "{t:?}");
    }

    #[test]
    fn utc_times_read_right() {
        assert_eq!(utc_text(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_text(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(utc_text(1_765_800_000), "2025-12-15T12:00:00Z");
        assert_eq!(utc_text(4_102_444_799), "2099-12-31T23:59:59Z");
    }

    #[test]
    fn a_record_line_is_time_what_and_why() {
        assert_eq!(
            log_line(1_765_800_000, "opened", "ALP-OS Password checked"),
            "2025-12-15T12:00:00Z opened ALP-OS Password checked\n"
        );
        assert_eq!(
            log_line(0, "closed", "screen locked"),
            "1970-01-01T00:00:00Z closed screen locked\n"
        );
    }

    #[test]
    fn an_opening_without_its_closing_is_found() {
        let open = log_line(1, "opened", "ALP-OS Password checked");
        let closed = log_line(2, "closed", "no typing");
        assert!(ends_open(&open));
        assert!(!ends_open(&format!("{open}{closed}")));
        assert!(!ends_open(""));
    }

    #[test]
    fn the_record_only_grows_and_stays_private() {
        let dir = std::env::temp_dir().join(format!("alp-admin-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("admin-shell.log");
        // An older file, made readable by mistake: kept, and made private.
        fs::write(&path, "older line\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        append_line(&path, &log_line(1, "opened", "ALP-OS Password checked")).unwrap();
        append_line(&path, &log_line(2, "closed", "exit or the one-hour limit")).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            "older line\n\
             1970-01-01T00:00:01Z opened ALP-OS Password checked\n\
             1970-01-01T00:00:02Z closed exit or the one-hour limit\n"
        );
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // A new file is private from the start.
        let fresh = dir.join("fresh.log");
        append_line(&fresh, "x\n").unwrap();
        assert_eq!(
            fs::metadata(&fresh).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_unit_is_named_after_the_pty() {
        assert_eq!(unit_name(7), "alp-admin-shell@7.service");
    }

    #[test]
    fn the_state_is_off_without_a_session() {
        assert_eq!(state_json().to_string(), r#"{"state":"off"}"#);
    }
}
