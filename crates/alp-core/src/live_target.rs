// SPDX-License-Identifier: AGPL-3.0-or-later
//! Setup v3 (ADR 0034): after the installer put ALP-OS on a disk, the
//! archive on the installed system's disks is prepared still from the
//! stick, so the password never crosses the restart. This module keeps the
//! short "install session" between the install and the restart and runs
//! the helper (`alpctl live target ...`, crate `alp-live`, module `target`)
//! in its own mount namespace:
//!
//! - `POST install/prepare {protection, password}`: once this boot's install
//!   finished; a job (`state.install.target`). Encrypting also makes the
//!   12 recovery words first and binds them as a pending key slot.
//! - `POST install/words`: the words to write down (encrypting only).
//! - `POST install/words/commit {words}`: three words typed back.
//! - `POST install/finish`: closes everything; then the screen says
//!   "Restart" (`setup.place` `installed`).
//!
//! The password is held here (`Zeroizing`) only for this session (the
//! helper reopens the installed index for the words) and is wiped by
//! `finish`; it never goes to argv, the environment, a file or a log.

use std::io::Write;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::Mutex;

use alp_live::fail::{self, Fail};
use alp_live::hide::hide;
use alp_live::recovery::Code;
use serde_json::{Value, json};
use zeroize::Zeroizing;

/// util-linux: a private mount namespace for the helper.
const UNSHARE: &str = "/usr/bin/unshare";
const ALPCTL: &str = "/usr/bin/alpctl";
/// util-linux / procps `kill`, for the helper's process group.
const KILL: &str = "/usr/bin/kill";

/// Where the session is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The helper prepares the archive.
    Running,
    /// It stopped; `install/prepare` may be sent again.
    Failed,
    /// Ready; encrypting: the words wait to be written down and typed back.
    Words,
    /// Ready, nothing more to answer: `install/finish` next.
    Ready,
    /// Closed: restart now.
    Done,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Phase::Running => "running",
            Phase::Failed => "failed",
            Phase::Words => "words",
            Phase::Ready => "ready",
            Phase::Done => "done",
        }
    }
}

struct Session {
    disk: String,
    protection: &'static str,
    password: Zeroizing<String>,
    /// Encrypting: the code bound as the pending slot, until typed back.
    code: Option<Code>,
    ask: [usize; 3],
    tries: u8,
    phase: Phase,
    message: String,
    /// The code and what the screen says.
    error: Option<(String, String)>,
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

fn session() -> std::sync::MutexGuard<'static, Option<Session>> {
    SESSION.lock().unwrap_or_else(|e| e.into_inner())
}

/// `state.install.target`.
pub fn state_json() -> Value {
    match session().as_ref() {
        None => Value::Null,
        Some(s) => json!({
            "state": s.phase.name(),
            "message": s.message,
            "encrypted": s.protection == "password",
            "error": s.error.as_ref().map(|(c, d)| json!({"code": c, "message": d})),
        }),
    }
}

/// An install session exists (from the install until its restart): a
/// planned restart then starts another disk, so it is never armed to open
/// this stick's index (ADR 0053).
pub fn active() -> bool {
    session().is_some()
}

/// The archive is not closed yet: no restart or shutdown now. Not `Failed`
/// (nothing runs) and not `Done` (the screen asks for the restart).
pub fn unfinished() -> bool {
    matches!(
        session().as_ref().map(|s| s.phase),
        Some(Phase::Running | Phase::Words | Phase::Ready)
    )
}

/// May a new install start? Not while the helper holds the installed
/// disk (running), or the archive on it waits for the words or the
/// finish: a new install would repartition a disk with open mappings and
/// mounts, or change the disk under the session (review, setup v3).
fn install_allowed(phase: Option<Phase>) -> bool {
    matches!(phase, None | Some(Phase::Failed) | Some(Phase::Done))
}

/// Called by `install/start` before it starts the installer: refuses while
/// a session holds the installed disk, else forgets the old session (the
/// new install gets a new one).
pub fn claim_for_install() -> Result<(), Fail> {
    let mut g = session();
    if !install_allowed(g.as_ref().map(|s| s.phase)) {
        return Err(Fail::new(
            "install.busy",
            "Your archive on the installed disk is being prepared. Finish it, or restart, first.",
        ));
    }
    *g = None;
    Ok(())
}

#[cfg(test)]
fn set_phase_for_test(phase: Option<Phase>) {
    *session() = phase.map(|phase| Session {
        disk: "vdb".into(),
        protection: "console",
        password: Zeroizing::new(String::new()),
        code: None,
        ask: [0; 3],
        tries: 0,
        phase,
        message: String::new(),
        error: None,
    });
}

/// The helper's command line: no secret, ever (they go to stdin).
pub fn helper_args(args: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = [
        "--mount",
        "--propagation",
        "private",
        ALPCTL,
        "live",
        "target",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    v.extend(args.iter().map(|s| (*s).to_string()));
    v
}

/// One helper stdout line: `PROGRESS <text>` or `RESULT <ok | code>`.
pub fn helper_line(line: &str) -> (Option<&str>, Option<&str>) {
    (
        line.strip_prefix("PROGRESS "),
        line.strip_prefix("RESULT ").map(str::trim),
    )
}

/// Run the helper with `stdin` (secrets, one per line); `say` gets its
/// progress. `Err((code, detail))` when it stopped.
fn helper(args: &[&str], stdin: &str, say: &mut dyn FnMut(&str)) -> Result<(), (String, String)> {
    // Its own process group: when the helper is killed (power, OOM, a
    // test), what it started (cryptsetup, systemd-cryptenroll, mkfs) would
    // live on in its mount namespace and keep the disk's mappings busy
    // (T-INST-06, CI 2026-12-06: "Device alp-index is still in use" on the
    // resumed prepare). The group goes with it below.
    let mut child = Command::new(UNSHARE)
        .process_group(0)
        .args(helper_args(args))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            (
                "ALP-INST-409".to_string(),
                format!("the helper did not start: {e}"),
            )
        })?;
    let given = child
        .stdin
        .take()
        .map_or(Ok(()), |mut i| i.write_all(stdin.as_bytes()));
    if let Err(e) = given {
        // What it says itself follows; this tells why it may say nothing.
        eprintln!("alpd: target: its input: {}", e.kind());
    }
    let stderr = child.stderr.take();
    let secrets = Zeroizing::new(stdin.to_string());
    let err = std::thread::spawn(move || {
        let mut last = String::new();
        if let Some(e) = stderr {
            for l in alp_live::fail::program_lines(e) {
                let l = hide(&l, secrets.as_bytes());
                eprintln!("alpd: target: {l}");
                if !l.trim().is_empty() {
                    last = l;
                }
            }
        }
        last
    });
    let mut result = None;
    if let Some(o) = child.stdout.take() {
        for l in alp_live::fail::program_lines(o) {
            match helper_line(&l) {
                (Some(p), _) => say(p),
                (_, Some(r)) => result = Some(r.to_string()),
                _ => {}
            }
        }
    }
    let ok = child.wait().is_ok_and(|s| s.success());
    end_group(child.id());
    let last = err.join().unwrap_or_default();
    match result {
        Some(r) if ok && r == "ok" => Ok(()),
        r => {
            // "ok" and then a failed end is a failure of the helper.
            let code = r
                .filter(|r| r != "ok")
                .unwrap_or_else(|| "ALP-INST-409".into());
            let detail = last
                .strip_prefix(&format!("{code}: "))
                .unwrap_or(&last)
                .to_string();
            Err((code, detail))
        }
    }
}

/// Ends whatever the helper's process group still holds (nothing after a
/// normal end; after a kill, the commands it had started).
fn end_group(pgid: u32) {
    let _ = Command::new(KILL)
        .args(group_kill_args(pgid))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// `kill -KILL -- -<pgid>`: the whole group, never a single process id.
fn group_kill_args(pgid: u32) -> [String; 3] {
    ["-KILL".into(), "--".into(), format!("-{pgid}")]
}

fn fail_of((code, detail): (String, String)) -> Fail {
    eprintln!("alpd: install: {code}: {detail}");
    Fail::new("install.target", fail::says(&code))
}

/// Starts preparing (a job). `disk`: the installed disk (this boot's
/// install); `code`/`ask`: the new words when encrypting.
pub fn begin(
    disk: String,
    protection: &'static str,
    password: Zeroizing<String>,
    code: Option<(Code, [usize; 3])>,
) -> Result<(), Fail> {
    {
        let mut g = session();
        match g.as_ref().map(|s| s.phase) {
            None | Some(Phase::Failed) => {}
            Some(Phase::Running) => {
                return Err(Fail::new("install.busy", "Your archive is being prepared."));
            }
            Some(_) => {
                return Err(Fail::new(
                    "install.prepared",
                    "Your archive was prepared already.",
                ));
            }
        }
        let (code, ask) = match code {
            Some((c, a)) => (Some(c), a),
            None => (None, [0; 3]),
        };
        *g = Some(Session {
            disk,
            protection,
            password,
            code,
            ask,
            tries: 0,
            phase: Phase::Running,
            message: "Preparing your archive…".into(),
            error: None,
        });
    }
    std::thread::spawn(|| {
        let (disk, level, input) = {
            let g = session();
            let Some(s) = g.as_ref() else { return };
            let mut input = Zeroizing::new(format!("{}\n", s.password.as_str()));
            if let Some(c) = &s.code {
                input.push_str(&c.unlock_secret(""));
                input.push('\n');
            }
            (s.disk.clone(), s.protection, input)
        };
        let r = helper(&["prepare", &disk, level], &input, &mut |m| {
            if let Some(s) = session().as_mut() {
                s.message = m.to_string();
            }
        });
        let mut g = session();
        if let Some(s) = g.as_mut() {
            match r {
                Ok(()) => {
                    s.phase = if s.code.is_some() {
                        Phase::Words
                    } else {
                        Phase::Ready
                    };
                    s.message = String::new();
                }
                Err(e) => {
                    s.phase = Phase::Failed;
                    s.error = Some((e.0.clone(), fail_of(e).message));
                }
            }
        }
    });
    Ok(())
}

/// The words waiting to be written down and the positions to type back.
pub fn words<T>(f: impl FnOnce(&Code, [usize; 3]) -> T) -> Result<T, Fail> {
    let g = session();
    match g.as_ref() {
        Some(s) if s.phase == Phase::Words => match &s.code {
            Some(c) => Ok(f(c, s.ask)),
            None => Err(no_words()),
        },
        _ => Err(no_words()),
    }
}

fn no_words() -> Fail {
    Fail::new(
        "recovery.no_pending",
        "No recovery words are waiting to be written down.",
    )
}

/// How a typed-back check ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checked {
    Right,
    /// Wrong; try again.
    Wrong,
    /// Too many wrong tries: a new code replaced it (show the new words).
    Replaced,
}

/// One helper call for the words at a time (the session lock is not held
/// while a helper runs, so the state answers meanwhile).
static WORDS_BUSY: Mutex<()> = Mutex::new(());

/// The installed disk and the password, for a helper call on the words.
fn words_call() -> Result<(String, Zeroizing<String>), Fail> {
    let g = session();
    let s = g
        .as_ref()
        .filter(|s| s.phase == Phase::Words)
        .ok_or_else(no_words)?;
    Ok((s.disk.clone(), s.password.clone()))
}

/// `right`: the three words matched (checked by the caller in constant
/// time). Right: the pending slot is committed. Wrong `max` times: the
/// code is cancelled and `fresh` (new words and positions) bound instead.
pub fn check(
    right: bool,
    max: u8,
    fresh: impl FnOnce() -> Result<(Code, [usize; 3]), Fail>,
) -> Result<Checked, Fail> {
    let Ok(_one) = WORDS_BUSY.try_lock() else {
        return Err(Fail::new("install.busy", "One moment, please."));
    };
    let (disk, pw) = words_call()?;
    let line = Zeroizing::new(format!("{}\n", pw.as_str()));
    if right {
        // The words follow the password, so the helper keeps their check
        // in the index (ADR 0054); stdin only, never the command line.
        let mut input = Zeroizing::new(format!("{}\n", pw.as_str()));
        if let Some(c) = session().as_ref().and_then(|s| s.code.as_ref()) {
            input.push_str(&c.phrase());
            input.push('\n');
        }
        helper(&["commit", &disk], &input, &mut |_| {}).map_err(fail_of)?;
        if let Some(s) = session().as_mut() {
            s.code = None;
            s.phase = Phase::Ready;
        }
        eprintln!("alpd: install: recovery code confirmed");
        return Ok(Checked::Right);
    }
    {
        let mut g = session();
        let Some(s) = g.as_mut() else {
            return Err(no_words());
        };
        s.tries = s.tries.saturating_add(1);
        if s.tries < max {
            return Ok(Checked::Wrong);
        }
    }
    helper(&["cancel", &disk], &line, &mut |_| {}).map_err(fail_of)?;
    // Cancelled on the disk, so no words are right from here on, also when
    // there are no new ones: preparing again binds a new code.
    let (code, ask) = match fresh() {
        Ok(new) => new,
        Err(e) => {
            if let Some(s) = session().as_mut() {
                s.code = None;
                s.tries = 0;
                s.phase = Phase::Failed;
                s.error = Some((e.code.unwrap_or(e.key).to_string(), e.message.clone()));
            }
            return Err(e);
        }
    };
    let mut input = Zeroizing::new(format!("{}\n", pw.as_str()));
    input.push_str(&code.unlock_secret(""));
    input.push('\n');
    let bound = helper(&["bind", &disk], &input, &mut |_| {});
    let mut g = session();
    let Some(s) = g.as_mut() else {
        return Err(no_words());
    };
    s.tries = 0;
    match bound {
        Ok(()) => {
            s.code = Some(code);
            s.ask = ask;
            Ok(Checked::Replaced)
        }
        Err(e) => {
            // The old code was cancelled and no new one bound: the archive
            // has no recovery code yet. Preparing again resumes (the pool
            // exists; new words are bound), see alp-live target::Resume.
            s.code = None;
            s.phase = Phase::Failed;
            let why = fail_of(e.clone());
            s.error = Some((e.0, why.message.clone()));
            Err(why)
        }
    }
}

/// Close everything before the restart and forget the password.
pub fn finish() -> Result<(), Fail> {
    {
        let g = session();
        match g.as_ref().map(|s| s.phase) {
            // Already closed: nothing to do, and no helper call during which a
            // new install could claim the session.
            Some(Phase::Done) => return Ok(()),
            Some(Phase::Ready) => {}
            _ => {
                return Err(Fail::new(
                    "install.not_ready",
                    "Your archive is not ready yet.",
                ));
            }
        }
    }
    helper(&["finish"], "", &mut |_| {}).map_err(fail_of)?;
    if let Some(s) = session().as_mut() {
        // Only the session that asked: a new install may have replaced it.
        if s.phase == Phase::Ready {
            s.password = Zeroizing::new(String::new());
            s.code = None;
            s.phase = Phase::Done;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_group_is_killed() {
        assert_eq!(group_kill_args(4242), ["-KILL", "--", "-4242"]);
    }

    #[test]
    fn no_secret_on_the_helper_command_line() {
        let a = helper_args(&["prepare", "vdb", "password"]);
        assert_eq!(
            a,
            [
                "--mount",
                "--propagation",
                "private",
                "/usr/bin/alpctl",
                "live",
                "target",
                "prepare",
                "vdb",
                "password"
            ]
        );
    }

    #[test]
    fn helper_lines() {
        assert_eq!(
            helper_line("PROGRESS Locking your disks…"),
            (Some("Locking your disks…"), None)
        );
        assert_eq!(helper_line("RESULT ok"), (None, Some("ok")));
        assert_eq!(
            helper_line("RESULT ALP-INST-410"),
            (None, Some("ALP-INST-410"))
        );
        assert_eq!(helper_line("other"), (None, None));
    }

    #[test]
    fn no_new_install_while_a_session_holds_the_disk() {
        // The helper may hold LUKS mappings and mounts on the installed
        // disk, or the words wait: a new install must not repartition it.
        for p in [Phase::Running, Phase::Words, Phase::Ready] {
            assert!(!install_allowed(Some(p)), "{p:?}");
        }
        for p in [None, Some(Phase::Failed), Some(Phase::Done)] {
            assert!(install_allowed(p), "{p:?}");
        }
        // A new install starts a new session (the old one is forgotten).
        set_phase_for_test(Some(Phase::Words));
        assert_eq!(claim_for_install().unwrap_err().key, "install.busy");
        assert_eq!(state_json()["state"], "words");
        set_phase_for_test(Some(Phase::Failed));
        claim_for_install().unwrap();
        assert_eq!(state_json(), Value::Null);
        // Finishing a closed session does nothing; a failed one is refused.
        set_phase_for_test(Some(Phase::Done));
        finish().unwrap();
        assert_eq!(state_json()["state"], "done");
        set_phase_for_test(Some(Phase::Failed));
        assert_eq!(finish().unwrap_err().key, "install.not_ready");
        // Restart and shutdown: only while the archive is not closed. Same
        // test as above: one session, so no second test may set it.
        for p in [Phase::Running, Phase::Words, Phase::Ready] {
            set_phase_for_test(Some(p));
            assert!(unfinished(), "{p:?}");
        }
        for p in [None, Some(Phase::Failed), Some(Phase::Done)] {
            set_phase_for_test(p);
            assert!(!unfinished(), "{p:?}");
        }
        set_phase_for_test(None);
    }

    #[test]
    fn phases_on_the_wire() {
        let names: Vec<&str> = [
            Phase::Running,
            Phase::Failed,
            Phase::Words,
            Phase::Ready,
            Phase::Done,
        ]
        .iter()
        .map(|p| p.name())
        .collect();
        assert_eq!(names, ["running", "failed", "words", "ready", "done"]);
    }
}
