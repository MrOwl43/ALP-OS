// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Advanced > "All files on this computer" (ADR 0085): GNOME's
//! Files in its own unit over the screen. `alp_live::fileman` opens the disks
//! for it; here it starts, is watched, and ends: when its window closes, with
//! the console's lock, when nobody uses it for the "Lock after" time, and
//! with alpd. As for the terminals, only a start alpd asked for can run (a
//! one-time ticket).

use std::fs;
use std::io::Write;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt, PermissionsExt, chown};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use alp_live::events;
use alp_live::fail::Fail;
use alp_live::fileman::{self, Opened, Place, UID, UNIT};
use serde_json::{Value, json};

use crate::live_admin_shell::Console;

const UNIT_FILE: &str = "/usr/lib/systemd/system/alp-files.service";
const TICKET: &str = "/run/alp-files/start.ok";
/// The screen's Wayland socket is in here (alp-screen.service).
const SCREEN_RUN: &str = "/run/alp-kiosk";
/// The same socket, where the file manager's user may reach it.
const SOCKET: &str = "/run/alp-files/wayland-0";
/// `dark` or `light`, as the screen.
const LOOKS: &str = "/run/alp-files/look";
const CPU: &str = "/sys/fs/cgroup/system.slice/alp-files.service/cpu.stat";
/// Left by the file manager when its last window is gone
/// (image/fileman/alp-files-end.c). It may still copy then.
const WINDOW_GONE: &str = "/run/alp-files-home/window-gone";
const START_SECS: u64 = 20;
const LOOK: Duration = Duration::from_secs(2);
/// Processor time in one look that says somebody uses it, or that it copies.
/// Doing nothing it takes under a fifth of this, one key more (T-FILEMAN-01
/// measures both; ADR 0085).
const USED_MICROS: u64 = 2_500;
/// Closing, and neither the program nor a disk did anything for so long: the
/// disk does not answer any more, and the person is told. Writing everything
/// may take much longer than this, but then the disk works all the time.
const NO_ANSWER: Duration = Duration::from_secs(180);

static RUNNING: AtomicBool = AtomicBool::new(false);
/// It was told to end, or has ended, and the disks are being let go.
static CLOSING: AtomicBool = AtomicBool::new(false);
/// [`NO_ANSWER`] is over, and what helps: `unplug` or `restart`.
static STUCK: Mutex<Option<&'static str>> = Mutex::new(None);
static TURN: Mutex<()> = Mutex::new(());
/// How the last one ended, until the next start.
static ENDED: Mutex<Option<&'static str>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Offered when the image carries the unit and the program.
pub fn available() -> bool {
    Path::new(UNIT_FILE).exists() && Path::new("/usr/bin/nautilus").exists()
}

/// `file_manager` in the state: `off`, `running`, or `closing` from the moment
/// its window is gone until every disk is let go. `ended`: how the disks that were changed were
/// left: `written` (they can be unplugged now), `saved` (written, all of them
/// inside the computer), `unwritten` (one may not have
/// everything) or `pulled` (one was unplugged while open). `stuck`: while
/// closing, a disk does not answer any more; what the person can do is
/// `unplug` it or `restart`.
pub fn state_json() -> Value {
    json!({
        "state": if !RUNNING.load(Ordering::SeqCst) {
            "off"
        } else if CLOSING.load(Ordering::SeqCst) || Path::new(WINDOW_GONE).exists() {
            "closing"
        } else {
            "running"
        },
        "ended": *lock(&ENDED),
        "stuck": *lock(&STUCK),
    })
}

fn place_json(p: &Place) -> Value {
    json!({
        "id": p.id, "name": p.name, "kind": p.kind, "fs": p.fs_type,
        "size_bytes": p.size_bytes, "refused": p.refused, "look_only": p.look_only,
        "ssd": p.ssd, "stick": p.stick,
    })
}

/// `POST file-manager/list`.
pub fn list_json() -> Value {
    json!({"places": fileman::list().iter().map(place_json).collect::<Vec<_>>()})
}

/// At alpd's start: one left by an earlier alpd has nobody signed in.
pub fn end_leftover() {
    if available() {
        let _ = fs::remove_file(TICKET);
        fileman::let_go_of_all();
    }
}

/// The newest socket cage listens on.
fn screen_socket(dir: &Path) -> Option<PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("wayland-"))
        .filter(|e| e.file_type().is_ok_and(|t| t.is_socket()))
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())
        .map(|e| e.path())
}

/// Gives the file manager's user the screen's socket: the same one under
/// another name, open to its group. The screen's own folder stays shut.
fn share_screen() -> Result<(), String> {
    let from = screen_socket(Path::new(SCREEN_RUN)).ok_or("the screen has no socket")?;
    let _ = fs::remove_file(SOCKET);
    fs::hard_link(&from, SOCKET)
        .and_then(|()| chown(SOCKET, None, Some(UID)))
        .and_then(|()| fs::set_permissions(SOCKET, fs::Permissions::from_mode(0o770)))
        .map_err(|e| format!("the screen's socket: {e}"))
}

/// `file-manager/start`, after alpd checked the sign-in and, with `change`
/// (the ids of the disks that may be changed), the password.
pub fn start(change: &[String], dark: bool, console: Console) -> Result<(), Fail> {
    let _turn = lock(&TURN);
    if RUNNING.load(Ordering::SeqCst) || active() {
        return Err(Fail::new(
            "fileman.running",
            "The file manager is already open.",
        ));
    }
    *lock(&ENDED) = None;
    let open = fileman::open(change)?;
    let begin = || -> Result<(), String> {
        share_screen()?;
        fs::write(LOOKS, if dark { "dark\n" } else { "light\n" }).map_err(|e| e.to_string())?;
        ticket().map_err(|e| format!("start ticket: {e}"))?;
        let ok = bounded("systemctl", &["start", UNIT], START_SECS);
        let _ = fs::remove_file(TICKET);
        (ok && active())
            .then_some(())
            .ok_or("it did not start".into())
    };
    if let Err(e) = begin() {
        eprintln!("alpd: file manager: {e}");
        stop_unit();
        open.close();
        return Err(Fail::new(
            "fileman.failed",
            "The file manager could not open.",
        ));
    }
    CLOSING.store(false, Ordering::SeqCst);
    RUNNING.store(true, Ordering::SeqCst);
    std::thread::spawn(move || watch(open, &console));
    Ok(())
}

/// `file-manager/stop` and the console lock.
pub fn stop() {
    let _turn = lock(&TURN);
    if RUNNING.load(Ordering::SeqCst) || available() && active() {
        CLOSING.store(true, Ordering::SeqCst);
        stop_unit();
    }
}

/// `usage_usec` of a `cpu.stat`.
fn cpu_micros(text: &str) -> Option<u64> {
    text.lines()
        .find_map(|l| l.strip_prefix("usage_usec "))?
        .trim()
        .parse()
        .ok()
}

/// Waits for `time`, or until the program has ended. Its folder of the
/// kernel goes with it, which costs nothing to look at; systemd has the last
/// word.
fn gone_within(time: Duration) -> bool {
    let end = Instant::now() + time;
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(200));
        if !Path::new(CPU).exists() {
            break;
        }
    }
    !active()
}

/// Since when nothing moves, by numbers that grow while something does.
struct Still {
    seen: u64,
    since: Instant,
}

impl Still {
    fn new(now: Instant) -> Self {
        Self {
            seen: 0,
            since: now,
        }
    }

    /// Nothing has moved for [`NO_ANSWER`].
    fn stands(&mut self, count: u64, now: Instant) -> bool {
        if count != self.seen {
            (self.seen, self.since) = (count, now);
        }
        now.duration_since(self.since) >= NO_ANSWER
    }
}

fn say(result: &'static str) {
    events::record(events::Event {
        at: events::now(),
        kind: "file_manager",
        disk: String::new(),
        size_bytes: 0,
        mode: None,
        fs: None,
        result,
        code: None,
    });
}

/// Waits for `done` and says meanwhile whether the disks still work.
fn until<T>(
    still: &mut Still,
    worked: impl Fn() -> u64,
    helps: &'static str,
    done: impl Fn() -> Option<T>,
) -> T {
    loop {
        if let Some(t) = done() {
            return t;
        }
        // It may start to answer again: then it is only slow.
        let stands = still.stands(worked(), Instant::now());
        let told = std::mem::replace(&mut *lock(&STUCK), stands.then_some(helps)).is_some();
        if stands && !told {
            eprintln!("alpd: file manager: a disk does not answer, it cannot be closed");
            say("unwritten");
        }
    }
}

fn watch(mut open: Opened, c: &Console) {
    let read = || cpu_micros(&fs::read_to_string(CPU).unwrap_or_default());
    let mut before = read();
    let mut used = Instant::now();
    let mut pulled = false;
    let mut looks = 0u32;
    let mut still = Still::new(Instant::now());
    loop {
        if gone_within(LOOK) {
            break;
        }
        let now = read();
        // Its window is gone and it copies nothing: it does not end by itself.
        let busy = before
            .zip(now)
            .is_none_or(|(a, b)| b - a.min(b) > USED_MICROS);
        if busy || !Path::new(WINDOW_GONE).exists() {
            still.since = Instant::now();
        }
        if still.stands(fileman::worked(&open.changed_disks()), Instant::now()) {
            eprintln!("alpd: file manager: it does not end by itself, closing it");
            stop();
            break;
        }
        if let (Some(a), Some(b)) = (before, now)
            && b.saturating_sub(a) > USED_MICROS
        {
            used = Instant::now();
            (c.in_use)();
        }
        before = now;
        if !(c.signed_in)() || used.elapsed() >= (c.lock_after)() {
            eprintln!("alpd: file manager: the console locked or nobody uses it, closing it");
            stop();
            break;
        }
        looks += 1;
        if looks.is_multiple_of(2) {
            pulled |= open.refresh();
        }
    }
    CLOSING.store(true, Ordering::SeqCst);
    let (external, changes) = (open.changes_external(), open.changes());
    let disks = open.changed_disks();
    let worked = || fileman::worked(&disks);
    let helps = if external { "unplug" } else { "restart" };
    let mut still = Still::new(Instant::now());
    until(&mut still, worked, helps, || {
        if !active() {
            return Some(());
        }
        stop_unit();
        std::thread::sleep(LOOK);
        None
    });
    // Without `TURN`: a disk may need minutes to write everything, and the
    // console's lock must not wait for it. `RUNNING` keeps a start away.
    // Beside: one that does not answer keeps whoever asks it waiting.
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let pulled = open.pulled_at_the_end();
        let _ = tx.send((pulled, open.close()));
    });
    let (gone, clean) = until(&mut still, worked, helps, || match rx.recv_timeout(LOOK) {
        Ok(r) => Some(r),
        Err(mpsc::RecvTimeoutError::Timeout) => None,
        Err(mpsc::RecvTimeoutError::Disconnected) => Some((false, false)),
    });
    pulled |= gone;
    let ended = match (pulled, clean) {
        // First: that disk is still plugged in, and must stay so.
        (_, false) => Some("unwritten"),
        (true, _) => Some("pulled"),
        _ if external => Some("written"),
        _ => changes.then_some("saved"),
    };
    *lock(&ENDED) = ended;
    let told = lock(&STUCK).take().is_some();
    // For whoever left the page meanwhile: a message that stays.
    if let Some(result) = ended.filter(|r| !(told && *r == "unwritten")) {
        say(result);
    }
    RUNNING.store(false, Ordering::SeqCst);
}

fn ticket() -> std::io::Result<()> {
    let _ = fs::remove_file(TICKET);
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(TICKET)?;
    f.write_all(b"1\n")?;
    f.sync_all()
}

fn stop_unit() {
    if !bounded("systemctl", &["stop", UNIT], START_SECS) {
        let _ = bounded("systemctl", &["kill", "--signal=SIGKILL", UNIT], 5);
    }
}

fn active() -> bool {
    bounded("systemctl", &["is-active", "--quiet", UNIT], 5)
}

/// Run a command for at most `secs`; true when it ended well in time.
fn bounded(cmd: &str, args: &[&str], secs: u64) -> bool {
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
                std::thread::sleep(Duration::from_millis(50));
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
    fn the_newest_socket_of_the_screen_is_shared() {
        let d = std::env::temp_dir().join(format!("alp-fm-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("wayland-9.lock"), "").unwrap();
        fs::write(d.join("wayland-8"), "").unwrap();
        assert_eq!(screen_socket(&d), None, "a file is no socket");
        let _a = std::os::unix::net::UnixListener::bind(d.join("wayland-1")).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let _b = std::os::unix::net::UnixListener::bind(d.join("wayland-0")).unwrap();
        assert_eq!(screen_socket(&d), Some(d.join("wayland-0")));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_unit_and_alpd_mean_the_same_things() {
        let unit = include_str!(
            "../../../image/mkosi.profiles/installed/extra/usr/lib/systemd/system/alp-files.service"
        );
        assert!(unit.contains(&format!("ExecStartPre=+/usr/bin/rm {TICKET}")));
        assert!(unit.contains("User=alp-files"));
        assert!(unit.contains(fileman::ROOT) && unit.contains(fileman::DISKS));
        let user = include_str!(
            "../../../image/mkosi.profiles/installed/extra/usr/lib/sysusers.d/alp-files.conf"
        );
        assert!(user.contains(&format!("u alp-files {UID}:{UID} ")));
        let start =
            include_str!("../../../image/mkosi.profiles/installed/extra/usr/lib/alp/alp-files");
        assert!(start.contains(SOCKET) && start.contains(LOOKS) && start.contains(fileman::PLACES));
    }

    #[test]
    fn closing_has_a_time_limit_only_when_nothing_moves() {
        let t = Instant::now();
        let at = |s: u64| t + Duration::from_secs(s);
        let mut s = Still::new(t);
        // Hours of writing: never stuck.
        for n in 1..200 {
            assert!(!s.stands(n, at(n * 60)), "{n}");
        }
        let last = 199 * 60;
        assert!(!s.stands(199, at(last + 179)));
        assert!(s.stands(199, at(last + 180)));
        // It answers again.
        assert!(!s.stands(200, at(last + 181)));
    }

    #[test]
    fn a_disk_that_does_not_answer_is_told_until_it_does() {
        let (looks, count) = (std::cell::Cell::new(0), std::cell::Cell::new(7u64));
        RUNNING.store(true, Ordering::SeqCst);
        CLOSING.store(true, Ordering::SeqCst);
        // Nothing has moved for the whole time already.
        let mut still = Still {
            seen: 7,
            since: Instant::now().checked_sub(NO_ANSWER).unwrap(),
        };
        let mut said = Vec::new();
        let seen = std::cell::RefCell::new(&mut said);
        let got = until(
            &mut still,
            || count.get(),
            "unplug",
            || {
                let s = state_json();
                seen.borrow_mut()
                    .push((s["state"].clone(), s["stuck"].clone()));
                looks.set(looks.get() + 1);
                if looks.get() == 2 {
                    count.set(8); // It answers again: only slow.
                }
                (looks.get() == 3).then_some("written")
            },
        );
        RUNNING.store(false, Ordering::SeqCst);
        assert_eq!(got, "written");
        let closing = json!("closing");
        assert_eq!(
            said,
            [
                (closing.clone(), Value::Null),
                (closing.clone(), json!("unplug")),
                (closing, Value::Null)
            ]
        );
    }

    #[test]
    fn processor_time_is_read() {
        assert_eq!(cpu_micros("usage_usec 1234\nuser_usec 1000\n"), Some(1234));
        assert_eq!(cpu_micros(""), None);
    }
}
