// SPDX-License-Identifier: AGPL-3.0-or-later
//! Installing ALP-OS from the start stick (0.2.8, ADR 0028 decision 2), for
//! the native screen. `alpd` runs as root; the screen does not. So the
//! screen asks here, and this module runs the installer program
//! (`alp-installer`, crate `alp-installer`) with fixed arguments:
//!
//! - `GET install/disks`: every connected disk, greyed ones with a reason
//!   (`alp-installer disks`).
//! - `POST install/plan` `{"system": "sda" | null, "keep_running": bool,
//!   "internal": bool, "data": ["sdb", ...], "space": "copy" | "all",
//!   "delete_os": ["nvme0n1"], "destroy_archive": ["sdb"]}` (`internal`: keeping the stick with
//!   new disks, scenario C `true` or Live `false`; the last two also take one
//!   name instead of a list):
//!   what would be erased, with what is on it now
//!   (`alp-installer plan ...`). Writes nothing.
//! - `POST install/start`: the same choice plus `"confirm_erase"`, the
//!   exact list of disks the user saw on the confirm screen. The installer
//!   refuses unless it equals the plan's erase list, discovers the disks
//!   again and stops if anything changed (`ALP-INST-401`).
//! - Both take `"keep_archive": true` with `system` (signed in, this system
//!   has its archive open): only ALP-OS moves, see [`keep`].
//! - First start of an installed system whose seed leaves the photos disks
//!   to be chosen (ADR 0032, `state.pool` `choose`): the same two calls
//!   with `{"first_start": true, "data": [...], "reopen": [...]}` (no
//!   `system`; no disk at all: the system disk's own room for photos).
//!   Refused once the seed no longer says "choose"; the installer checks
//!   that again itself (`alp-installer first-start`).
//!
//! Progress shows in `state.install`. Only one install runs at a time.
//! Disk names are kernel names checked here before they reach a command
//! line (letters and digits only), and the installer only uses names from
//! its own fresh discovery.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

use alp_live::fail::{self, Fail};
use serde_json::{Value, json};

mod keep;
pub(crate) use keep::{Archive, busy as keep_busy};

/// Where the installer image ships the program.
pub const BIN: &str = "/usr/bin/alp-installer";

/// This image can install (the installer image ships the program).
pub fn available() -> bool {
    Path::new(BIN).exists()
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Job {
    running: bool,
    percent: u8,
    key: String,
    message: String,
    /// `ok`, or the `ALP-INST-*` code it stopped with.
    result: Option<String>,
    detail: String,
    /// The disk ALP-OS is being installed on (kernel name), for preparing
    /// its archive from the stick afterwards (setup v3, ADR 0034).
    system: Option<String>,
    /// After a good install: the installed disk's `alp-state` partition
    /// UUID, which pins that disk for the helper (kernel names can move).
    target: Option<String>,
    /// The archive of this system was closed for it ([`keep`]).
    keeps: bool,
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);

fn job() -> std::sync::MutexGuard<'static, Option<Job>> {
    JOB.lock().unwrap_or_else(|e| e.into_inner())
}

/// An install is running now (a scheduled restart waits, ADR 0053).
pub fn running() -> bool {
    job().as_ref().is_some_and(|j| j.running)
}

/// The archive of this system is closed for an install that takes it along:
/// while that runs, and once it is done. It must not open here again.
pub fn holds_archive() -> bool {
    holds(job().as_ref())
}

fn holds(j: Option<&Job>) -> bool {
    j.is_some_and(|j| j.keeps && (j.running || j.result.as_deref() == Some("ok")))
}

/// The disk this boot installed ALP-OS on, once the install finished well
/// (setup v3: its archive is prepared next, from the stick): its
/// `alp-state` partition UUID, never a kernel name.
pub fn installed_disk() -> Option<String> {
    installed_of(job().as_ref())
}

fn installed_of(j: Option<&Job>) -> Option<String> {
    j.filter(|j| !j.running && j.result.as_deref() == Some("ok"))
        .and_then(|j| j.target.clone())
}

/// `state.install`.
pub fn state_json() -> Value {
    let j = job().clone();
    json!({
        "available": available(),
        "job": j.map(|j| json!({
            "running": j.running,
            "percent": j.percent,
            "key": j.key,
            "message": j.message,
            "result": j.result,
            "detail": j.detail,
            // Whether ALP-OS itself goes on a disk (else only the archive).
            "installs": j.system.is_some(),
        })),
        "target": crate::live_target::state_json(),
    })
}

fn bad(msg: &str) -> Fail {
    Fail::new("request.invalid", msg.to_string())
}

/// A kernel disk name: `sda`, `nvme0n1`, `mmcblk0`. Nothing else reaches
/// the installer's command line.
fn disk_name(v: &Value) -> Result<String, Fail> {
    let s = v.as_str().ok_or_else(|| bad("A disk name is missing."))?;
    let ok = (2..=32).contains(&s.len())
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    if ok {
        Ok(s.to_string())
    } else {
        Err(bad("That is not a disk name."))
    }
}

fn names(v: &Value) -> Result<Vec<String>, Fail> {
    match v {
        Value::Null => Ok(Vec::new()),
        Value::Array(a) if a.len() <= 32 => a.iter().map(disk_name).collect(),
        _ => Err(bad("The disk list is not a list.")),
    }
}

/// The installer's arguments for a choice (`plan` or `install`).
fn choice_args(cmd: &str, b: &Value) -> Result<Vec<String>, Fail> {
    let yes = |k: &str| match b.get(k) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(v)) => Ok(*v),
        Some(_) => Err(bad(&format!("\"{k}\" is true or false."))),
    };
    let (keep, first) = (yes("keep_running")?, yes("first_start")?);
    let mut args = Vec::new();
    match (&b["system"], keep) {
        _ if first && (keep || !b["system"].is_null()) => {
            return Err(bad(
                "At the first start only the disks for your photos are chosen.",
            ));
        }
        (Value::Null, false) if first => {
            if cmd == "plan" {
                args.push("plan".into());
                args.push("--first-start".into());
            } else {
                args.push("first-start".into());
            }
        }
        (Value::Null, true) => {
            args.push(
                if cmd == "plan" {
                    "plan"
                } else {
                    "keep-running"
                }
                .to_string(),
            );
            if cmd == "plan" {
                args.push("--keep-running".into());
            }
        }
        (s, false) if !s.is_null() => {
            args.push(cmd.to_string());
            args.push("--system".into());
            args.push(disk_name(s)?);
        }
        _ => {
            return Err(bad(
                "Choose a disk for the system, or keep running from the stick.",
            ));
        }
    }
    let data = names(&b["data"])?;
    // Keeping the stick: the archive's new disks are inside the computer
    // (scenario C) or outside it (Live), as the screen's way says; the
    // installer checks the disks against it (never an internal disk on the
    // Live way, whoever asks).
    let internal = match b.get("internal") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(i)) => Some(*i),
        Some(_) => return Err(bad("\"internal\" is true or false.")),
    };
    match (keep && !first, internal) {
        (true, Some(true)) => args.push("--internal".into()),
        (true, Some(false)) => args.push("--external".into()),
        (true, None) if !data.is_empty() => {
            return Err(bad(
                "Say whether the archive goes inside this computer or on an outside disk.",
            ));
        }
        (false, Some(_)) => {
            return Err(bad("\"internal\" is only for keeping the stick."));
        }
        _ => {}
    }
    for d in data {
        args.push("--data".into());
        args.push(d);
    }
    // The disks with Windows or macOS, and those with an old ALP-Archive,
    // each confirmed in the delete wizard (the installer checks that each is
    // one it writes to).
    for (key, flag) in [
        ("delete_os", "--delete-os"),
        ("destroy_archive", "--destroy-archive"),
    ] {
        let disks = match &b[key] {
            one @ Value::String(_) => vec![disk_name(one)?],
            list => names(list)?,
        };
        for d in disks {
            args.push(flag.into());
            args.push(d);
        }
    }
    // Two disks: a second copy of everything is the standard; "space":
    // "all" uses both disks' whole space instead (owner 2026-12-21).
    let space = b.get("space").filter(|v| !v.is_null());
    match space.map(|v| v.as_str().unwrap_or_default()) {
        None | Some("copy") => {}
        Some("all") => args.push("--all-space".into()),
        Some(_) => return Err(bad("\"space\" is \"copy\" or \"all\".")),
    }
    // Old archive disks to open again with the recovery words (never
    // erased; the installer checks they are archive disks).
    for d in names(&b["reopen"])? {
        args.push("--reopen".into());
        args.push(d);
    }
    Ok(args)
}

/// The installer refused: `RESULT <code>` on stdout, `<code>: detail` on
/// stderr.
fn refusal(stdout: &str, stderr: &str) -> Fail {
    let code = stdout
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix("RESULT "))
        .unwrap_or("ALP-INST-400")
        .trim()
        .to_string();
    let detail = stderr
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("The installer stopped.");
    let detail = detail
        .strip_prefix(&format!("{code}: "))
        .unwrap_or(detail)
        .to_string();
    eprintln!("alpd: install: {code}: {detail}");
    Fail::new("install.refused", fail::says(&code))
}

/// How long the installer may look at the disks.
const LOOK_WITHIN: std::time::Duration = std::time::Duration::from_secs(180);

fn run_json(args: &[String]) -> Result<Value, Fail> {
    if !available() {
        return Err(Fail::new(
            "install.unavailable",
            "This system cannot install ALP-OS. Start from the ALP-OS stick.",
        ));
    }
    // Only looks at the disks; one that does not answer must not hold the
    // page for ever (audit K007-04).
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let (good, stdout, stderr) = alp_live::job::run_out(BIN, &words, LOOK_WITHIN).map_err(|e| {
        eprintln!("alpd: install: {e:?}");
        Fail::new(
            "install.refused",
            "The installer did not start: a disk does not answer",
        )
    })?;
    if !good {
        return Err(refusal(&stdout, &stderr));
    }
    serde_json::from_str(stdout.trim()).map_err(|_| {
        Fail::new(
            "install.refused",
            "The installer gave an unreadable answer.",
        )
    })
}

/// `GET install/disks`.
pub fn disks() -> Result<Value, Fail> {
    let mut v = run_json(&["disks".to_string()])?;
    // For the picture and its word only; asked here, not by the installer,
    // so that the answer is kept and a slow disk hides no other.
    let report = alp_hw::inspect::inspect(&alp_hw::inspect::Roots::system());
    let ssds = alp_live::disks::usb_ssds_in(&report);
    let turning = alp_live::disks::usb_turning_in(&report);
    // A hard disk or SSD on USB for certain: it may hold a second copy.
    let drives = alp_live::disks::usb_drives_in(&report);
    for d in v["disks"].as_array_mut().into_iter().flatten() {
        d["ssd"] = ssds.iter().any(|n| d["name"] == n.as_str()).into();
        d["usb_turns"] = turning.iter().any(|n| d["name"] == n.as_str()).into();
        d["usb_drive"] = drives.iter().any(|n| d["name"] == n.as_str()).into();
    }
    Ok(v)
}

/// A first-start choice (ADR 0032) only while the installed system's seed
/// still leaves the photos disks to be chosen; keeping the stick never once
/// a seed or an archive exists (it would write another seed over it, even
/// over an unreadable one).
fn first_start_allowed(b: &Value) -> Result<(), Fail> {
    first_start_rule(
        b["first_start"].as_bool() == Some(true),
        alp_live::pool::seed_choose(),
    )?;
    keep_rule(
        b["keep_running"].as_bool() == Some(true),
        Path::new(alp_live::pool::SEED).exists() || alp_live::pool::record().is_some(),
    )
}

fn keep_rule(keep: bool, settled: bool) -> Result<(), Fail> {
    if keep && settled {
        return Err(Fail::new(
            "install.chosen",
            "The disks for your photos were chosen already.",
        ));
    }
    Ok(())
}

/// `install/start` at the first start only once the password is set
/// (`setup`: no password yet), so nothing is erased before it (ADR 0032).
pub fn password_first(b: &Value, no_password_yet: bool) -> Result<(), Fail> {
    if b["first_start"].as_bool() == Some(true) && no_password_yet {
        return Err(Fail::new(
            "install.password_first",
            "Choose your ALP-OS Password first.",
        ));
    }
    Ok(())
}

/// While the seed says "choose" only the first-start choice is taken (no
/// keep-running or install plan writing another seed over it); a
/// first-start choice only then.
fn first_start_rule(first: bool, choose: bool) -> Result<(), Fail> {
    match (first, choose) {
        (true, false) => Err(Fail::new(
            "install.chosen",
            "The disks for your photos were chosen already.",
        )),
        (false, true) => Err(Fail::new(
            "install.first_start",
            "Choose the disks for your photos in the setup.",
        )),
        _ => Ok(()),
    }
}

/// No USB stick or memory card is one of two disks (owner 2026-12-30), also
/// when the page did not know it.
fn no_stick_of_two(b: &Value) -> Result<(), Fail> {
    let data = names(&b["data"])?;
    if data.len() > 1 && !alp_live::disks::may_hold_copies(&data) {
        return Err(Fail::new("disk.stick", NO_STICK));
    }
    Ok(())
}

/// Said for a stick, and for a USB disk that did not say what it is.
pub(crate) const NO_STICK: &str = "One of these disks is a USB stick or a memory card, or it did not say that it is a hard disk or SSD. Unplug a USB hard disk or SSD, plug it in again, and choose it once more.";

/// `POST install/plan`.
pub fn plan(b: &Value) -> Result<Value, Fail> {
    let with_archive = match keep::asked(b)? {
        true => Some(keep::with_disks(b)?),
        false => None,
    };
    let b = with_archive.as_ref().unwrap_or(b);
    let args = choice_args("plan", b)?;
    first_start_allowed(b)?;
    no_stick_of_two(b)?;
    run_json(&args)
}

/// One stdout line of a running install: `PROGRESS <pct> <i>/<n> <key> <message>`
/// or `RESULT <ok | code>`.
fn apply_line(j: &mut Job, line: &str) {
    if let Some(rest) = line.strip_prefix("PROGRESS ") {
        let mut it = rest.splitn(4, ' ');
        if let (Some(p), Some(_), Some(k)) = (it.next(), it.next(), it.next()) {
            j.percent = p.parse().unwrap_or(j.percent).min(100);
            j.key = k.to_string();
            j.message = it.next().unwrap_or_default().to_string();
        }
    } else if let Some(r) = line.strip_prefix("RESULT ") {
        j.result = Some(r.trim().to_string());
    }
}

/// `POST install/start`: starts the install and answers at once; progress
/// in `state.install`. `archive`: this system's own, for an install that
/// takes it along.
pub(crate) fn start(b: &Value, archive: impl Archive) -> Result<Value, Fail> {
    let keeps = keep::asked(b)?;
    let with_archive = match keeps {
        true => Some(keep::with_disks(b)?),
        false => None,
    };
    let b = with_archive.as_ref().unwrap_or(b);
    let mut args = choice_args("install", b)?;
    first_start_allowed(b)?;
    no_stick_of_two(b)?;
    let confirm = names(&b["confirm_erase"])?;
    // Keeping the stick and the first start may erase nothing (an old
    // archive, or the system disk's own room for photos); an install
    // always erases its system disk.
    let may_erase_none =
        b["keep_running"].as_bool() == Some(true) || b["first_start"].as_bool() == Some(true);
    if confirm.is_empty() && !may_erase_none {
        return Err(bad("Confirm which disks will be erased."));
    }
    args.push("--confirm-erase".into());
    args.push(confirm.join(","));
    // The plan's digest of what the Confirm page showed (the installer
    // recomputes it right before writing; ALP-INST-401 when it differs).
    let token = b["confirm_token"].as_str().unwrap_or_default();
    if token.len() != 64 || !token.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(bad("Confirm the disks again: the plan shown is missing."));
    }
    args.push("--confirm-token".into());
    args.push(token.to_string());
    if !available() {
        return Err(Fail::new(
            "install.unavailable",
            "This system cannot install ALP-OS. Start from the ALP-OS stick.",
        ));
    }
    let before = {
        let mut g = job();
        if g.as_ref().is_some_and(|j| j.running) {
            return Err(Fail::new(
                "install.busy",
                "ALP-OS is already being installed.",
            ));
        }
        // Setup v3: never while the archive on the last installed disk is
        // being prepared or waits for its words (review blocker 1).
        crate::live_target::claim_for_install()?;
        g.replace(Job {
            running: true,
            key: "install.start".into(),
            message: "Starting…".into(),
            system: (b["keep_running"].as_bool() != Some(true)
                && b["first_start"].as_bool() != Some(true))
            .then(|| disk_name(&b["system"]).ok())
            .flatten(),
            keeps,
            ..Job::default()
        })
    };
    if keeps {
        std::thread::spawn(move || install_closed(&archive, &args));
        return Ok(state_json());
    }
    let child = match installer(&args) {
        Ok(c) => c,
        Err(e) => {
            // What an earlier install left stays known.
            *job() = before;
            return Err(Fail::new(
                "install.refused",
                format!("The installer did not start: {e}"),
            ));
        }
    };
    std::thread::spawn(move || {
        follow(child);
    });
    Ok(state_json())
}

fn installer(args: &[String]) -> std::io::Result<Child> {
    Command::new(BIN)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
}

/// The install that takes the archive along: it is closed first.
fn install_closed(archive: &impl Archive, args: &[String]) {
    let step = |(key, message): (&str, &str)| {
        if let Some(j) = job().as_mut() {
            j.key = key.into();
            j.message = message.into();
        }
    };
    let install = || match installer(args) {
        Ok(child) => follow(child),
        Err(e) => {
            eprintln!("alpd: install: the installer did not start: {e}");
            not_started("ALP-INST-400", &fail::says("ALP-INST-400"));
            false
        }
    };
    if let Err(why) = keep::install(archive, step, install) {
        not_started(why.code(), why.words());
    }
}

/// It ended before the installer ran: nothing was written.
fn not_started(code: &str, words: &str) {
    if let Some(j) = job().as_mut() {
        j.running = false;
        j.result = Some(code.into());
        j.detail = words.into();
    }
}

/// Reads the installer's progress until it ends; whether it ended well.
fn follow(mut child: Child) -> bool {
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    // The last stderr line explains a refusal; read it on its own
    // thread so a full pipe never blocks the installer.
    let err = std::thread::spawn(move || {
        let mut last = String::new();
        if let Some(e) = stderr {
            for l in alp_live::fail::program_lines(e) {
                eprintln!("alpd: installer: {l}");
                if !l.trim().is_empty() {
                    last = l;
                }
            }
        }
        last
    });
    if let Some(o) = stdout {
        for l in alp_live::fail::program_lines(o) {
            if let Some(j) = job().as_mut() {
                apply_line(j, &l);
            }
        }
    }
    let status = child.wait();
    let last = err.join().unwrap_or_default();
    // Pin the installed disk now, while its kernel name is the one the
    // installer just used (setup v3, review).
    let good = status.as_ref().is_ok_and(|s| s.success())
        && job().as_ref().and_then(|j| j.result.as_deref()) == Some("ok");
    let system = job().as_ref().and_then(|j| j.system.clone());
    let target = match system {
        Some(name) if good => {
            // The next step needs it: a slow disk is looked at again.
            let mut t = None;
            for _ in 0..3 {
                let s = Command::new("udevadm")
                    .args(["settle", "--timeout=30"])
                    .status();
                if !s.as_ref().is_ok_and(|s| s.success()) {
                    eprintln!("alpd: install: udevadm settle: {s:?}");
                }
                let report = alp_hw::inspect::inspect(&alp_hw::inspect::Roots::system());
                t = alp_live::target::state_partuuid(&report.disks, &name);
                if t.is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
            if t.is_none() {
                eprintln!("alpd: install: the installed disk's alp-state was not found");
            }
            t
        }
        _ => None,
    };
    let mut g = job();
    if let Some(j) = g.as_mut() {
        j.running = false;
        let ok = status.map(|s| s.success()).unwrap_or(false);
        j.target = target;
        match (&j.result, ok) {
            (Some(r), true) if r == "ok" => j.percent = 100,
            _ => {
                let code = failure_code(j.result.as_deref());
                let detail = last.strip_prefix(&format!("{code}: ")).unwrap_or(&last);
                eprintln!("alpd: install: {code}: {detail}");
                j.detail = fail::says(&code);
                j.result = Some(code);
            }
        }
    }
    good
}

/// The error code for an installer that did not finish well. A printed
/// `ok` followed by a failed exit (or an unreadable exit) is a failure and
/// must never be published as success.
fn failure_code(printed: Option<&str>) -> String {
    match printed {
        Some(r) if r != "ok" => r.to_string(),
        _ => "ALP-INST-400".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_disks_need_an_answer_from_both_and_one_does_not() {
        // Neither is there, so neither said that it is a hard disk or SSD.
        let two = json!({ "data": ["sdzy", "sdzz"] });
        assert_eq!(no_stick_of_two(&two).unwrap_err().key, "disk.stick");
        assert!(no_stick_of_two(&json!({ "data": ["sdzy"] })).is_ok());
    }

    #[test]
    fn an_ok_result_with_a_failed_exit_is_an_error() {
        assert_eq!(failure_code(Some("ok")), "ALP-INST-400");
        assert_eq!(failure_code(None), "ALP-INST-400");
        assert_eq!(failure_code(Some("ALP-INST-410")), "ALP-INST-410");
    }

    #[test]
    fn only_a_finished_install_names_its_disk() {
        // Named by its alp-state partition UUID, read right after the
        // install (review: kernel names can move).
        let u = "0a0b0c0d-0000-4000-8000-000000000006";
        let mut j = Job {
            running: true,
            system: Some("vdb".into()),
            target: Some(u.into()),
            ..Job::default()
        };
        assert_eq!(installed_of(Some(&j)), None);
        j.running = false;
        j.result = Some("ALP-INST-401".into());
        assert_eq!(installed_of(Some(&j)), None);
        j.result = Some("ok".into());
        assert_eq!(installed_of(Some(&j)).as_deref(), Some(u));
        j.target = None;
        assert_eq!(installed_of(Some(&j)), None, "never the kernel name");
        assert_eq!(installed_of(None), None);
    }

    #[test]
    fn a_closed_archive_opens_here_again_only_after_a_failed_install() {
        let mut j = Job {
            running: true,
            keeps: true,
            ..Job::default()
        };
        assert!(holds(Some(&j)));
        j.running = false;
        j.result = Some("ok".into());
        assert!(holds(Some(&j)));
        j.result = Some("ALP-INST-401".into());
        assert!(!holds(Some(&j)));
        // Any other install leaves the archive alone.
        j = Job {
            running: true,
            ..Job::default()
        };
        assert!(!holds(Some(&j)));
        assert!(!holds(None));
    }

    #[test]
    fn only_kernel_disk_names_reach_the_installer() {
        for ok in ["sda", "nvme0n1", "mmcblk0", "vdb"] {
            assert_eq!(disk_name(&json!(ok)).unwrap(), ok);
        }
        for bad in [
            "",
            "a",
            "-x",
            "--confirm-erase",
            "sda1/",
            "../sda",
            "SDA",
            "sd a",
            "1sda",
        ] {
            assert!(disk_name(&json!(bad)).is_err(), "{bad}");
        }
        assert!(disk_name(&json!(3)).is_err());
    }

    #[test]
    fn choices_become_fixed_arguments() {
        let a = choice_args("plan", &json!({"system": "sda", "data": ["sdb", "sde"]})).unwrap();
        assert_eq!(
            a,
            ["plan", "--system", "sda", "--data", "sdb", "--data", "sde"]
        );
        let a = choice_args("install", &json!({"system": "sda"})).unwrap();
        assert_eq!(a, ["install", "--system", "sda"]);
        let a = choice_args(
            "plan",
            &json!({"system": "sda", "data": ["sdb", "sde"], "space": "all"}),
        )
        .unwrap();
        assert_eq!(a.last().map(String::as_str), Some("--all-space"));
        // The install itself gets the same flag as the plan it confirms.
        let a = choice_args(
            "install",
            &json!({"system": "sda", "data": ["sdb", "sde"], "space": "all"}),
        )
        .unwrap();
        assert_eq!(a.last().map(String::as_str), Some("--all-space"));
        let a = choice_args("plan", &json!({"system": "sda", "space": "copy"})).unwrap();
        assert_eq!(a, ["plan", "--system", "sda"]);
        assert!(choice_args("plan", &json!({"system": "sda", "space": "raid0"})).is_err());
        let a = choice_args(
            "plan",
            &json!({"system": "nvme0n1", "delete_os": "nvme0n1"}),
        )
        .unwrap();
        assert_eq!(a, ["plan", "--system", "nvme0n1", "--delete-os", "nvme0n1"]);
        assert!(choice_args("plan", &json!({"system": "sda", "delete_os": "../x"})).is_err());
        let a = choice_args(
            "plan",
            &json!({"system": "sda", "data": ["sdb"], "destroy_archive": "sdb"}),
        )
        .unwrap();
        assert_eq!(
            a,
            [
                "plan",
                "--system",
                "sda",
                "--data",
                "sdb",
                "--destroy-archive",
                "sdb"
            ]
        );
        assert!(choice_args("plan", &json!({"system": "sda", "destroy_archive": "-x"})).is_err());
        // Two disks for the archive, each confirmed.
        let two = json!({"system": "sda", "data": ["sdb", "sdc"],
                         "delete_os": ["sda", "sdc"], "destroy_archive": ["sdb"]});
        let a = choice_args("plan", &two).unwrap();
        assert_eq!(
            a[7..],
            [
                "--delete-os",
                "sda",
                "--delete-os",
                "sdc",
                "--destroy-archive",
                "sdb"
            ]
        );
        for bad in [json!(["sda", "-x"]), json!(["sda", 1]), json!(true)] {
            let b = json!({"system": "sda", "destroy_archive": bad});
            assert!(choice_args("plan", &b).is_err(), "{b}");
        }

        let a = choice_args(
            "plan",
            &json!({"keep_running": true, "internal": false, "data": ["sdb"]}),
        )
        .unwrap();
        assert_eq!(a, ["plan", "--keep-running", "--external", "--data", "sdb"]);
        // The way must be said when a disk is prepared; not for a restore.
        assert!(choice_args("plan", &json!({"keep_running": true, "data": ["sdb"]})).is_err());
        let a = choice_args("plan", &json!({"keep_running": true, "reopen": ["sdb"]})).unwrap();
        assert_eq!(a, ["plan", "--keep-running", "--reopen", "sdb"]);
        assert!(choice_args("plan", &json!({"system": "sda", "internal": true})).is_err());
        assert!(choice_args("plan", &json!({"system": "sda", "internal": "true"})).is_err());
        assert!(
            choice_args(
                "plan",
                &json!({"keep_running": true, "internal": "false", "data": ["sdb"]})
            )
            .is_err()
        );
        let a = choice_args(
            "install",
            &json!({"system": "sda", "reopen": ["sdb", "sdc"]}),
        )
        .unwrap();
        assert_eq!(
            a,
            [
                "install", "--system", "sda", "--reopen", "sdb", "--reopen", "sdc"
            ]
        );
        assert!(choice_args("install", &json!({"system": "sda", "reopen": ["../x"]})).is_err());
        let a = choice_args(
            "install",
            &json!({"keep_running": true, "internal": true, "data": ["sdb"]}),
        )
        .unwrap();
        assert_eq!(a, ["keep-running", "--internal", "--data", "sdb"]);
        // First start of an installed system (ADR 0032): disks only.
        let a = choice_args("plan", &json!({"first_start": true, "data": ["sdb"]})).unwrap();
        assert_eq!(a, ["plan", "--first-start", "--data", "sdb"]);
        let a = choice_args("install", &json!({"first_start": true})).unwrap();
        assert_eq!(a, ["first-start"]);
        let a = choice_args("install", &json!({"first_start": true, "reopen": ["sdc"]})).unwrap();
        assert_eq!(a, ["first-start", "--reopen", "sdc"]);
        assert!(choice_args("plan", &json!({"first_start": true, "system": "sda"})).is_err());
        assert!(choice_args("plan", &json!({"first_start": true, "keep_running": true})).is_err());
        assert!(choice_args("plan", &json!({"first_start": true, "data": ["-x"]})).is_err());
        assert!(choice_args("plan", &json!({})).is_err());
        assert!(choice_args("plan", &json!({"system": "sda", "keep_running": true})).is_err());
        assert!(choice_args("plan", &json!({"system": "sda", "data": "sdb"})).is_err());
    }

    #[test]
    fn keeping_the_stick_never_writes_over_a_seed_or_an_archive() {
        assert!(keep_rule(true, false).is_ok());
        assert!(keep_rule(false, true).is_ok());
        assert_eq!(keep_rule(true, true).unwrap_err().key, "install.chosen");
    }

    #[test]
    fn the_first_start_erases_only_after_the_password() {
        let first = json!({"first_start": true});
        assert_eq!(
            password_first(&first, true).unwrap_err().key,
            "install.password_first"
        );
        assert!(password_first(&first, false).is_ok());
        assert!(password_first(&json!({"system": "sda"}), true).is_ok());
    }

    #[test]
    fn a_choose_seed_takes_only_the_first_start_choice() {
        assert!(first_start_rule(true, true).is_ok());
        assert!(first_start_rule(false, false).is_ok());
        assert_eq!(
            first_start_rule(true, false).unwrap_err().key,
            "install.chosen"
        );
        assert_eq!(
            first_start_rule(false, true).unwrap_err().key,
            "install.first_start"
        );
    }

    #[test]
    fn first_start_needs_a_seed_that_says_choose() {
        // No seed on the build machine: refused before the installer runs.
        if alp_live::pool::seed_choose() {
            return;
        }
        let f = plan(&json!({"first_start": true})).unwrap_err();
        assert_eq!(f.key, "install.chosen");
        let b = json!({"first_start": true, "confirm_token": "ab".repeat(32)});
        let f = start(&b, keep::tests::Fake::new("")).unwrap_err();
        assert_eq!(f.key, "install.chosen");
    }

    #[test]
    fn reads_the_installer_output() {
        let mut j = Job::default();
        apply_line(&mut j, "PROGRESS 40 3/7 install.copy Copying the system…");
        assert_eq!((j.percent, j.key.as_str()), (40, "install.copy"));
        assert_eq!(j.message, "Copying the system…");
        apply_line(&mut j, "PROGRESS 900 x");
        assert_eq!(j.percent, 40);
        apply_line(&mut j, "RESULT ALP-INST-401");
        assert_eq!(j.result.as_deref(), Some("ALP-INST-401"));
        let f = refusal("RESULT ALP-INST-401\n", "ALP-INST-401: sdb changed\n");
        assert_eq!(f.key, "install.refused");
        assert_eq!(f.message, "The disks changed before installing.");
    }
}
