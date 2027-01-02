// SPDX-License-Identifier: AGPL-3.0-or-later
//! `alp-installer`: scripted front end of the installer library, for the VM
//! tests (T-INST-*) until the native screen drives the same library.
//!
//!   alp-installer list
//!   alp-installer disks                      (JSON, for alpd and the screen)
//!   alp-installer plan --system <disk> [--data <disk>]...   (JSON; writes nothing)
//!   alp-installer plan --keep-running [--internal | --external] [--data <disk>]... (one of the two with --data)
//!   alp-installer plan --first-start [--data <disk>]... [--reopen <disk>]...
//!   alp-installer install --system <disk> [--data <disk>]... --confirm-erase <disk,disk,...> --confirm-token <hex>
//!   alp-installer keep-running (--internal | --external) --data <disk>... --confirm-erase <disk,...> --confirm-token <hex>
//!   alp-installer first-start [--data <disk>]... [--reopen <disk>]... --confirm-erase <disk,...> --confirm-token <hex>
//!
//! `install --system <disk>` with no `--data` and no `--reopen` keeps the
//! photos on the system disk ("this disk"; setup v3, ADR 0034: every choice
//! is made before installing, and the archive is prepared from the stick).
//! `first-start` is kept for one release for installs left by 0.2.87 with
//! a seed that says `archive = "choose"` (ADR 0032); it refuses on a system
//! whose seed does not say "choose".
//!
//! Disk names are only looked up in the fresh discovery; `--confirm-erase`
//! must name exactly the disks the plan erases (the scripted stand-in for
//! the Confirm screen), and `--confirm-token` the `confirm_token` that
//! `plan` printed: a digest of the plan and of the erased disks' identity,
//! recomputed here right before writing (ALP-INST-401 when it differs).
//! `--delete-os <disk>` and `--destroy-archive <disk>` (once for each disk
//! the person confirmed in the delete wizard) let a disk of this plan be
//! erased although it holds Windows or macOS, or an old archive.
//! Exit 0 on success; otherwise the `ALP-INST-*` code
//! is printed and the exit status is 1.

use std::process::ExitCode;

use alp_hw::inspect::archive_share::count_disks;
use alp_hw::inspect::blockdev::{
    self, Assessed, Context, Limits, Ours, Reason, Verdict, discover_looked, reopenable,
};
use alp_installer::exec::{
    ContractDigest, ExecConfig, LSBLK_ID_ARGS, LSBLK_LIST_ARGS, execute, parse_identities,
};
use alp_installer::plan::{Choice, MIN_DATA_DISK_BYTES, ProfileChoice, StartPath, checked_plan};
use alp_installer::run::{Runner, SystemRunner};

/// Hardware profile in the image (same file `alpctl live` reads).
const PROFILE: &str = "/usr/share/alp/profiles/generic-x86_64.toml";

fn limits() -> Result<Limits, String> {
    let text = std::fs::read_to_string(PROFILE).map_err(|e| format!("{PROFILE}: {e}"))?;
    let t: toml::Table = text.parse().map_err(|e| format!("{PROFILE}: {e}"))?;
    let get = |k: &str| {
        t.get(k)
            .and_then(toml::Value::as_integer)
            .and_then(|v| u64::try_from(v).ok())
            .ok_or(format!("{PROFILE}: missing {k}"))
    };
    Ok(Limits {
        system_and_data_bytes: get("min_single_disk_bytes")?,
        system_bytes: get("min_system_disk_bytes")?,
        data_bytes: MIN_DATA_DISK_BYTES,
    })
}

/// The disk this computer started from, and whether another connected disk
/// fits just as well.
fn boot_disk() -> (Option<String>, bool) {
    let r = alp_hw::inspect::inspect(&alp_hw::inspect::Roots::system());
    let disk = r.disks.into_iter().find(|d| d.is_system_disk);
    (disk.map(|d| d.id.0), r.start_unclear)
}

fn lsblk(r: &mut SystemRunner, args: &[&str]) -> Result<String, String> {
    let args: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    match r.run("lsblk", &args, None) {
        Ok(o) if o.ok() => Ok(o.stdout),
        Ok(o) => Err(format!("lsblk: {}", o.stderr.trim())),
        Err(e) => Err(format!("lsblk: {e}")),
    }
}

/// `first-start` runs only on an installed system whose seed still leaves
/// the photos disks to be chosen (ADR 0032): never where a pool exists or
/// another plan was confirmed.
fn archive_still_to_choose() -> Result<(), String> {
    let paths = alp_core::state::paths();
    if let Some(e) = pool_there(&paths.root.join("pool.toml")) {
        return Err(e);
    }
    let file = paths.firstboot_seed;
    let text = std::fs::read_to_string(&file).map_err(|e| {
        format!(
            "{}: {e}: the photos disks were chosen already",
            file.display()
        )
    })?;
    let seed = alp_core::firstboot::FirstbootSeed::from_toml(&text)
        .map_err(|e| format!("{}: {e}", file.display()))?;
    if seed.choose_archive {
        Ok(())
    } else {
        Err("the photos disks were chosen already".into())
    }
}

/// Why keep-running must not write a seed here: the running state already
/// has an archive or a seed (readable or not). `None`: nothing there yet.
fn state_settled() -> Option<String> {
    let paths = alp_core::state::paths();
    settled_in(&paths.root.join("pool.toml"), &paths.firstboot_seed)
}

fn settled_in(pool: &std::path::Path, seed: &std::path::Path) -> Option<String> {
    if let Some(e) = pool_there(pool) {
        return Some(e);
    }
    match there(seed) {
        Ok(false) => None,
        Ok(true) => Some(format!(
            "{} exists: the photos disks are chosen with first-start or were chosen already",
            seed.display()
        )),
        Err(e) => Some(format!("{}: {e}", seed.display())),
    }
}

/// The name exists, whatever it is (a link to nothing too). Only "not
/// found" is "no": a state that cannot be read is never an empty one.
fn there(file: &std::path::Path) -> std::io::Result<bool> {
    match std::fs::symlink_metadata(file) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn pool_there(pool: &std::path::Path) -> Option<String> {
    match there(pool) {
        Ok(false) => None,
        Ok(true) => Some("this system already has its archive".into()),
        Err(e) => Some(format!("{}: {e}", pool.display())),
    }
}

/// The choice for a command line. Setup v3 (ADR 0034): every answer is
/// given before installing, so an install never leaves the photos disks to
/// the first start; with no `--data` the photos stay on the system disk
/// ("this disk", refused when it has no room for both).
fn choice_for(path: StartPath, data: Vec<String>, reopen: Vec<String>, all_space: bool) -> Choice {
    Choice {
        path,
        data_disks: data,
        profile: if all_space {
            ProfileChoice::AllSpace
        } else {
            ProfileChoice::Auto
        },
        reopen_disks: reopen,
        archive_later: false,
    }
}

/// The plan writes a new ALP-OS or a new archive on this very disk.
fn written(path: &StartPath, data: &[String], disk: &str) -> bool {
    matches!(path, StartPath::InstallTo { system_disk } if system_disk == disk)
        || data.iter().any(|d| d == disk)
}

/// Windows, macOS or an old ALP-OS is deleted only on a disk that this plan writes: for
/// ALP-OS itself or for the archive (owner 2026-12-30: "erase with a
/// warning", each disk confirmed by itself). Never at the first start.
fn delete_os_fits(path: &StartPath, data: &[String], disk: &str) -> bool {
    *path != StartPath::FirstStart && written(path, data, disk)
}

/// An old archive is destroyed only to make ALP-OS or the new archive on
/// that very disk. The name is one the kernel gave: the disk must hold an
/// old archive now, or another disk came in its place since the person
/// confirmed.
fn destroy_fits(disks: &[Assessed], path: &StartPath, data: &[String], disk: &str) -> bool {
    written(path, data, disk)
        && disks
            .iter()
            .any(|a| a.disk.name == disk && reopenable(&a.disk) && !a.disk.own_archive)
}

fn fail(code: &str, detail: &str) -> ExitCode {
    eprintln!("{code}: {detail}");
    say(&format!("RESULT {code}"));
    ExitCode::from(1)
}

/// One line for the caller. One that stopped reading must not stop the work
/// half way, and `println!` panics on a closed pipe (K022-01). (A restart of
/// the daemon itself ends the install with it, by its unit: such a half
/// install is offered to be erased again.)
fn say(line: &str) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}").and_then(|()| out.flush());
}

/// Held by a run that may write, from before it looks at the state until
/// it ends: two of them passed the same checks and wrote over each other
/// (K022-05). `None`: another one is at work, or the lock cannot be taken.
fn only_writer() -> Option<std::fs::File> {
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open("/run/alp-installer-writes.lock")
        .ok()?;
    f.try_lock().ok()?;
    Some(f)
}

fn main() -> ExitCode {
    alp_core::hide::quiet_panics();
    // An argument that is not text is an unknown one, not a crash.
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    // Before the disks are asked, which can take a while.
    if args.is_empty() {
        eprintln!("usage: alp-installer list | install ... | keep-running ...");
        return ExitCode::from(2);
    }
    let limits = match limits() {
        Ok(l) => l,
        Err(e) => return fail("ALP-INST-400", &e),
    };
    let (boot, boot_unclear) = boot_disk();
    // The disks with Windows, macOS or an old ALP-OS that the person confirmed in the
    // delete wizard (0.3): read before the discovery, which uses them.
    // The loop below checks that each stood once, as an option of its own;
    // the disk lists (`list`, `disks`) ignore them.
    let confirmed_disks = |flag: &str| -> Vec<String> {
        if matches!(args.first().map(String::as_str), Some("list" | "disks")) {
            return Vec::new();
        }
        args.windows(2)
            .filter(|w| w[0] == flag)
            .map(|w| w[1].clone())
            .collect()
    };
    let delete_os = confirmed_disks("--delete-os");
    // The same for the disks whose old archive is destroyed.
    let destroy_archive = confirmed_disks("--destroy-archive");
    let sd_cards = alp_hw::inspect::sd_cards(&alp_hw::inspect::Roots::system().sys);
    // A disk of this system's own archive is never an "old archive" to
    // destroy, open or closed.
    let archive_parts = alp_live::pool::record().map_or_else(Vec::new, |r| r.members);
    let ctx = Context {
        boot_disk: boot.as_deref(),
        sd_cards: &sd_cards,
        limits,
        delete_os: &delete_os,
        destroy_archive: &destroy_archive,
        ours: Ours {
            sys: Some(std::path::Path::new("/sys")),
            archive_parts: &archive_parts,
        },
    };
    // To the end of the run, before the state and the disks are looked at.
    let writes = matches!(
        args.first().map(String::as_str),
        Some("install" | "keep-running" | "first-start")
    );
    let _only_writer = match writes.then(only_writer) {
        None => None,
        Some(Some(f)) => Some(f),
        Some(None) => return fail("ALP-INST-402", "another setup of the disks is running"),
    };
    let mut runner = SystemRunner;
    // Held until the list is made: one run never unmounts another's look, nor
    // takes a partition the other looks at for one in use.
    let guard = (!matches!(args.first().map(String::as_str), Some("list")))
        .then(alp_installer::look::lock)
        .flatten();
    let mut disks = match lsblk(&mut runner, LSBLK_LIST_ARGS).and_then(|j| {
        let mut probe = SystemRunner;
        let mut looker = SystemRunner;
        // `list` is the developer's view: no looks inside.
        let looks = guard.is_some();
        if looks {
            alp_installer::look::clean_up(&mut looker);
        }
        discover_looked(
            &j,
            &ctx,
            &mut |d| alp_installer::run::probe_signatures(&mut probe, d),
            &mut |p| {
                if looks {
                    alp_installer::look::look(&mut looker, p)
                } else {
                    None
                }
            },
        )
        .map_err(|e| e.to_string())
    }) {
        Ok(mut d) => {
            if guard.is_some() {
                count_disks(d.iter_mut().map(|a| &mut a.disk));
            }
            d
        }
        Err(e) => return fail("ALP-INST-400", &e),
    };
    // Free again: the install takes it itself for its own list.
    drop(guard);
    let Some(cmd) = args.first() else {
        eprintln!("usage: alp-installer list | install ... | keep-running ...");
        return ExitCode::from(2);
    };
    if cmd == "list" {
        for a in &disks {
            let what = match &a.verdict {
                Verdict::Usable { roles, contents } => format!("usable {roles:?} {contents:?}"),
                Verdict::NotUsable(r @ Reason::TooSmall { .. }) => r.text(),
                Verdict::NotUsable(r) => format!("not usable: {}", r.key()),
            };
            println!(
                "DISK {} {} {} {what}",
                a.disk.name, a.disk.size_bytes, a.disk.model
            );
        }
        return ExitCode::SUCCESS;
    }
    if cmd == "disks" {
        println!("{}", alp_installer::view::disks(&disks, &ctx));
        return ExitCode::SUCCESS;
    }
    let mut system = None;
    let mut keep = false;
    let mut first = false;
    let mut all_space = false;
    let mut internal: Option<bool> = None;
    let (mut delete_os_seen, mut destroy_seen) = (Vec::new(), Vec::new());
    let mut data = Vec::new();
    let mut reopen = Vec::new();
    let mut confirm = Vec::new();
    let mut token = String::new();
    let mut once = std::collections::BTreeSet::new();
    let mut it = args.iter().skip(1);
    while let Some(flag) = it.next() {
        if matches!(
            flag.as_str(),
            "--system" | "--confirm-token" | "--confirm-erase"
        ) && !once.insert(flag)
        {
            return fail("ALP-INST-402", &format!("{flag} may be given only once"));
        }
        if flag == "--keep-running" {
            keep = true;
            continue;
        }
        if flag == "--first-start" {
            first = true;
            continue;
        }
        if flag == "--all-space" {
            all_space = true;
            continue;
        }
        if flag == "--internal" || flag == "--external" {
            if internal.is_some() {
                return fail(
                    "ALP-INST-402",
                    "--internal or --external may be given only once",
                );
            }
            internal = Some(flag == "--internal");
            continue;
        }
        let Some(value) = it.next() else {
            return fail("ALP-INST-402", &format!("{flag} needs a value"));
        };
        match flag.as_str() {
            "--system" => system = Some(value.clone()),
            "--data" => data.push(value.clone()),
            "--reopen" => reopen.push(value.clone()),
            // Read before the discovery (above); checked against the
            // choice below. Once for each disk.
            "--delete-os" | "--destroy-archive" => {
                let seen = if flag == "--delete-os" {
                    &mut delete_os_seen
                } else {
                    &mut destroy_seen
                };
                if seen.contains(value) {
                    return fail("ALP-INST-402", &format!("{flag} may name a disk only once"));
                }
                seen.push(value.clone());
            }
            "--confirm-token" => token = value.clone(),
            "--confirm-erase" => {
                confirm = value
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            }
            _ => return fail("ALP-INST-402", &format!("unknown option {flag}")),
        }
    }
    // Exactly what the discovery was told: a flag that stood as another
    // option's value counts for nothing.
    if delete_os != delete_os_seen {
        return fail("ALP-INST-402", "--delete-os needs a disk name");
    }
    if destroy_archive != destroy_seen {
        return fail("ALP-INST-402", "--destroy-archive needs a disk name");
    }
    let path = match (cmd.as_str(), system, keep, first) {
        ("install" | "plan", Some(s), false, false) => StartPath::InstallTo { system_disk: s },
        ("keep-running", None, _, false) | ("plan", None, true, false) => StartPath::KeepRunning,
        ("first-start", None, false, _) | ("plan", None, false, true) => StartPath::FirstStart,
        _ => {
            return fail(
                "ALP-INST-402",
                "install needs --system; keep-running and first-start take none",
            );
        }
    };
    // An install erases a disk and copies from the one that started: never
    // while it is a guess which one that is. Nor is an old ALP-OS deleted
    // then: it could be the running one.
    let old_alp_os = delete_os.iter().any(|n| {
        disks.iter().any(|a| {
            a.disk.name == *n && blockdev::find_system(&a.disk) == Some(blockdev::System::AlpOs)
        })
    });
    if boot_unclear && (old_alp_os || matches!(path, StartPath::InstallTo { .. })) {
        return fail(
            alp_installer::exec::CODE_UNCLEAR,
            "two disks with the same ALP-OS are connected: leave only the one you start from connected",
        );
    }
    if path == StartPath::FirstStart
        && let Err(e) = archive_still_to_choose()
    {
        return fail("ALP-INST-402", &e);
    }
    // Keep-running writes a seed into the running system's state: never
    // over a seed already there (an installed system's "choose" seed, or a
    // damaged one) or over an archive (fail closed).
    if path == StartPath::KeepRunning
        && let Some(e) = state_settled()
    {
        return fail("ALP-INST-402", &e);
    }
    if internal.is_some() && path != StartPath::KeepRunning {
        return fail(
            "ALP-INST-402",
            "--internal and --external are for keep-running only",
        );
    }
    if path == StartPath::KeepRunning
        && let Err(e) = alp_installer::plan::keep_running_place(&disks, &data, internal)
    {
        return fail("ALP-INST-402", &e);
    }
    if let Some(d) = delete_os.iter().find(|d| !delete_os_fits(&path, &data, d)) {
        return fail(
            "ALP-INST-402",
            &format!("--delete-os {d}: only a disk that ALP-OS or the new archive is put on"),
        );
    }
    if let Some(d) = destroy_archive
        .iter()
        .find(|d| !destroy_fits(&disks, &path, &data, d))
    {
        return fail(
            "ALP-INST-402",
            &format!(
                "--destroy-archive {d}: only a disk with an old archive that ALP-OS or the new one is put on"
            ),
        );
    }
    let choice = choice_for(path, data, reopen, all_space);
    // To show what it would do, the archive of this system is taken as
    // closed: alpd reads and closes it before the install starts, and the
    // install itself reads it again and refuses a disk in use.
    let shown = cmd == "plan";
    if shown {
        alp_installer::plan::as_if_closed(&mut disks, &choice.reopen_disks);
    }
    let own: Vec<String> = disks
        .iter()
        .filter(|a| a.disk.own_archive)
        .map(|a| a.disk.name.clone())
        .collect();
    let whole = |d: &str| match shown && own.iter().any(|o| o == d) {
        true => Ok(Some(alp_live::pool::WholeOld {
            disks: own.clone(),
            missing: 0,
        })),
        false => alp_live::pool::whole_old(d, None),
    };
    let p = match checked_plan(&disks, &choice, &archive_parts, &whole) {
        Ok(p) => p,
        Err(e) => return fail(e.code, &e.detail),
    };
    let confirmed = match lsblk(&mut runner, LSBLK_ID_ARGS).and_then(|j| parse_identities(&j)) {
        Ok(i) => i,
        Err(e) => return fail("ALP-INST-400", &e),
    };
    let fresh = alp_installer::view::confirm_token(&p, &confirmed);
    if cmd == "plan" {
        let mut v = alp_installer::view::plan(&p);
        v["confirm_token"] = fresh.into();
        println!("{v}");
        return ExitCode::SUCCESS;
    }
    let erased: Vec<String> = p.erases.iter().map(|e| e.disk.clone()).collect();
    if erased != confirm {
        return fail(
            "ALP-INST-402",
            &format!("the plan erases {erased:?}; --confirm-erase must name exactly these"),
        );
    }
    // What the person confirmed must still be what is connected: same
    // plan, same contents, same disks (code review 2026-11-25: kernel
    // names alone could point at a disk swapped in meanwhile).
    if token != fresh {
        return fail(
            "ALP-INST-401",
            "the disks changed after they were confirmed (or no --confirm-token)",
        );
    }
    let mut cfg = ExecConfig::image_defaults(boot, sd_cards, limits);
    cfg.delete_os = delete_os.clone();
    cfg.destroy_archive = destroy_archive.clone();
    cfg.archive_parts.clone_from(&archive_parts);
    cfg.image_version = std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.strip_prefix("IMAGE_VERSION="))
                .map(|v| v.trim().trim_matches('"').to_string())
        })
        .unwrap_or_default();
    cfg.cmdline = std::fs::read_to_string("/proc/cmdline").unwrap_or_default();
    cfg.vendor = std::fs::read_to_string("/sys/class/dmi/id/sys_vendor").unwrap_or_default();
    cfg.roothash = cfg
        .cmdline
        .split_whitespace()
        .find_map(|w| w.strip_prefix("roothash="))
        .map(str::to_string);
    // The installer's clock; first boot only records it (no decision rests on it).
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    cfg.confirmed_at = alp_installer::seed::rfc3339_utc(now);
    let r = execute(
        &p,
        &confirmed,
        &cfg,
        &mut runner,
        &ContractDigest,
        &mut |e| {
            say(&format!(
                "PROGRESS {} {}/{} {} {}",
                e.percent, e.step, e.steps, e.key, e.message
            ));
        },
    );
    match r {
        Ok(()) => {
            say("RESULT ok");
            ExitCode::SUCCESS
        }
        Err(e) => fail(e.code, &format!("step {}: {}", e.step, e.detail)),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Context, Limits, choice_for, delete_os_fits, destroy_fits, discover_looked, settled_in,
    };
    use alp_installer::plan::StartPath;

    /// Setup v3 (ADR 0034): every choice is made before installing, so an
    /// install never leaves the photos for later ("choose" seed). No
    /// `--data`: system and photos on the one disk ("this disk").
    #[test]
    fn an_install_never_leaves_the_photos_for_later() {
        let sys = || StartPath::InstallTo {
            system_disk: "vda".into(),
        };
        let c = choice_for(sys(), vec![], vec![], false);
        assert!(!c.archive_later);
        assert!(c.data_disks.is_empty());
        let c = choice_for(sys(), vec!["vdb".into()], vec![], false);
        assert!(!c.archive_later);
        assert_eq!(c.data_disks, ["vdb"]);
        let c = choice_for(StartPath::KeepRunning, vec!["vdb".into()], vec![], false);
        assert!(!c.archive_later);
        assert_eq!(
            c.profile,
            alp_installer::plan::ProfileChoice::Auto,
            "a second copy by default"
        );
        let c = choice_for(sys(), vec!["vdb".into(), "vdc".into()], vec![], true);
        assert_eq!(
            c.profile,
            alp_installer::plan::ProfileChoice::AllSpace,
            "--all-space"
        );
    }

    #[test]
    fn windows_is_deleted_only_on_a_disk_this_plan_writes() {
        let sys = StartPath::InstallTo {
            system_disk: "nvme0n1".into(),
        };
        assert!(delete_os_fits(&sys, &[], "nvme0n1"));
        assert!(!delete_os_fits(&sys, &["nvme0n1".into()], "sdb"));
        assert!(delete_os_fits(&sys, &["sdb".into()], "sdb"));
        assert!(delete_os_fits(
            &StartPath::KeepRunning,
            &["nvme0n1".into()],
            "nvme0n1"
        ));
        assert!(!delete_os_fits(&StartPath::KeepRunning, &[], "nvme0n1"));
        assert!(!delete_os_fits(
            &StartPath::FirstStart,
            &["nvme0n1".into()],
            "nvme0n1"
        ));
    }

    #[test]
    fn an_old_archive_is_destroyed_only_for_the_new_one_on_that_disk() {
        let usb = |name: &str, label: &str| {
            serde_json::json!({"name": name, "type": "disk", "size": 64_000_000_000u64,
                "model": "Same", "tran": "usb", "pttype": "gpt", "children": [
                {"name": format!("{name}1"), "type": "part", "size": 60_000_000_000u64,
                 "pttype": "gpt", "parttype": "0fc63daf-8483-4772-8e79-3d69d8477de4",
                 "partlabel": label, "fstype": "btrfs", "label": "alp-pool",
                 "mountpoints": [null]}]})
        };
        let j = serde_json::json!({"blockdevices":
            [usb("sdb", "alp-data"), usb("sdc", "photos"), usb("sdd", "alp-data")]});
        let ctx = Context {
            sd_cards: &[],
            boot_disk: None,
            limits: Limits {
                system_bytes: 1,
                system_and_data_bytes: 1,
                data_bytes: 1,
            },
            delete_os: &[],
            destroy_archive: &["sdb".to_string()],
            ours: alp_hw::inspect::blockdev::Ours::default(),
        };
        let l = discover_looked(&j.to_string(), &ctx, &mut |_| None, &mut |_| None).unwrap();
        let live = StartPath::KeepRunning;
        let on = |disk: &str| StartPath::InstallTo {
            system_disk: disk.into(),
        };
        assert!(destroy_fits(&l, &live, &["sdb".into()], "sdb"));
        assert!(!destroy_fits(&l, &live, &["sdb".into()], "sdd"));
        assert!(!destroy_fits(&l, &live, &[], "sdb"));
        // Installing ALP-OS on it, or the archive's second disk.
        assert!(destroy_fits(&l, &on("sdb"), &[], "sdb"));
        assert!(destroy_fits(
            &l,
            &on("sda"),
            &["sdb".into(), "sdd".into()],
            "sdd"
        ));
        assert!(!destroy_fits(&l, &on("sda"), &[], "sdb"));
        // Another disk took the confirmed one's name.
        assert!(!destroy_fits(&l, &live, &["sdc".into()], "sdc"));
        assert!(!destroy_fits(&l, &on("sdc"), &[], "sdc"));
        assert!(!destroy_fits(&l, &live, &["sde".into()], "sde"));
    }

    #[test]
    fn keep_running_refuses_any_seed_or_archive() {
        let dir = std::env::temp_dir().join(format!("alp-settled-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (pool, seed) = (dir.join("pool.toml"), dir.join("firstboot-seed.toml"));
        assert!(settled_in(&pool, &seed).is_none());
        // A damaged seed counts too (fail closed).
        std::fs::write(&seed, "not toml [").unwrap();
        assert!(settled_in(&pool, &seed).is_some());
        std::fs::remove_file(&seed).unwrap();
        std::fs::write(&pool, "").unwrap();
        assert!(settled_in(&pool, &seed).is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
