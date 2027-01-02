// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Backup Disk > "Add a hard disk" (ADR 0058): the console API
//! around [`alp_live::diskadd`], which does the work.
//!
//! Routes (all behind the console sign-in):
//! - `GET archive/disk/add`: may a second disk be added, what is asked for,
//!   and the disks for the cards; reads only;
//! - `POST archive/disk/add/check {disk_id, partuuids}`: this one disk
//!   again, with what is lost on it, and a `confirm` for the next call;
//! - `POST archive/disk/add {disk_id, partuuids, confirm, password, erase,
//!   os_erase, words, passphrase}`: the job `disk.add`. The disk is erased.
//!   Copying starts right after and is in `state.archive.adding`;
//! - `POST archive/disk/add/retry`: try again now after a problem;
//! - `POST archive/disk/add/leave {password}`: the job `disk.leave`, back to
//!   one disk. Nothing is erased;
//! - `POST archive/disk/alone {password, lost, accept_loss?}`: the job `disk.alone`, on with
//!   the good disk of a mirror alone (ADR 0068). `lost` is the disk that goes,
//!   as `state.archive.replaces_part` named it. Nothing is erased.
//!
//! The same routes replace a broken disk of a mirror (ADR 0068): `replaces`
//! then says which one, and the `confirm` is good for that one only.
//!
//! What the screen shows before a disk is erased (STOP, LAST CHANCE) cannot
//! be checked here, so the request has to say it: `erase` when the disk is
//! not empty, `os_erase` when an operating system is on it. The `confirm` is
//! good once, for the disk exactly as `check` saw it.

use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use alp_live::archive::Part;
use alp_live::diskadd::{self, Fit, Needs, Secrets};
use alp_live::fail::Fail;
use alp_live::pool::{AddStep, Record};
use alp_live::{archive, disks, format, immich, immich_restore, index, job, pool};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::{
    Job, Live, RecoveryInput, body, busy, disk_and_parts, disk_facts, field, format_refusal,
    job_slot_taken, lock, os_erase_allowed, password_field, recovery_input, systemctl,
};
use crate::console::{Request, Response};
use crate::live_install;

const ADD: &str = "disk.add";
const LEAVE: &str = "disk.leave";
const ALONE: &str = "disk.alone";

const NOT_OPEN: &str = "restart ALP-OS to open your ALP-Archive";

/// The archive stays open and in use while this job runs.
pub(super) fn keeps_open(job: &str) -> bool {
    [ADD, LEAVE, ALONE].contains(&job)
}

/// Not everything is on the new disk yet.
fn copying(a: &pool::Adding) -> bool {
    matches!(a.step, AddStep::Copy | AddStep::Replace)
}

/// The disks that hold the archive, by name: not the one still joining.
pub(super) fn holds_all(rec: Option<&Record>) -> Vec<String> {
    let Some(r) = rec else { return Vec::new() };
    (0..r.members.len())
        .filter(|i| {
            r.adding
                .as_ref()
                .is_none_or(|a| !copying(a) || r.members[*i] != a.part)
        })
        .map(|i| r.name(i))
        .collect()
}

/// Why no disk can be added ([`diskadd::refusal`]) in words.
fn refused(why: &str) -> Fail {
    let (key, words) = match why {
        "adding" => (
            "disk_add.running",
            "Files are being copied to a new hard disk already.",
        ),
        "alone" => (
            "disk_add.alone",
            "ALP-OS is still getting your ALP-Archive ready for one hard disk. Then you can add a second one.",
        ),
        "two_disks" => (
            "disk_add.two_disks",
            "Your ALP-Archive uses two hard disks already.",
        ),
        "connected_again" => (
            "disk_add.connected_again",
            "Both hard disks of your ALP-Archive are connected again. Restart ALP-OS: it then uses both, and nothing has to be replaced.",
        ),
        "older_copy" => (
            "disk_add.older_copy",
            "The newest photos are only on the hard disk that is missing or broken, so it cannot be replaced. Connect it again and restart ALP-OS. If it is broken, copy your photos from the other hard disk to another place.",
        ),
        "copy_unknown" => (
            "disk_add.copy_unknown",
            "ALP-OS cannot tell whether the newest photos are on the hard disk that is left, so the other one cannot be replaced. Connect it again and restart ALP-OS. If it is broken, copy your photos from the other hard disk to another place.",
        ),
        "folder" => (
            "disk_add.folder",
            "This ALP-Archive is a folder on a disk. A second hard disk can be added only to an ALP-Archive that has a hard disk of its own.",
        ),
        _ => (
            "disk_add.not_open",
            "Your ALP-Archive has to be open, with its hard disk connected. Then try again.",
        ),
    };
    Fail::new(key, words)
}

fn too_small(f: &Fit) -> Fail {
    Fail::new(
        "disk_add.too_small",
        format!(
            "This hard disk is too small. It needs at least {} for what is in your ALP-Archive now.",
            size_words(f.needed_bytes)
        ),
    )
    .with_code(diskadd::CODE)
}

fn size_words(bytes: u64) -> String {
    const GB: u64 = 1_000_000_000;
    if bytes >= 1000 * GB {
        // Rounded up: a disk of the size named here is big enough.
        let tenths = bytes.div_ceil(100 * GB);
        format!("{}.{} TB", tenths / 10, tenths % 10)
    } else {
        format!("{} GB", bytes.div_ceil(GB))
    }
}

/// What the job said when it did not work.
pub(super) fn failed(id: &str, message: &str) -> Fail {
    if message == diskadd::WORDS_WRONG {
        return Fail::new(
            "recovery.wrong",
            "These words do not open this archive. Nothing was changed; please check them and try again.",
        );
    }
    if message == diskadd::JOINS_LATER {
        return Fail::new(
            "disk_add.joins_later",
            "The new hard disk is ready, but your ALP-Archive could not use it yet. Restart ALP-OS; the copying then goes on by itself. Your photos are safe on the other hard disk.",
        );
    }
    if message == diskadd::FIRST_BEHIND {
        return first_behind();
    }
    if message == NOT_OPEN {
        return Fail::new(
            "disk_add.one_later",
            "Your ALP-Archive goes on with one hard disk, but it could not be opened yet. Restart ALP-OS; the rest then goes on by itself. Nothing was deleted.",
        );
    }
    if id == LEAVE {
        return Fail::new(
            "disk_add.leave_failed",
            format!(
                "Your ALP-Archive could not go back to one hard disk: {message}. It still works, and nothing was deleted from it."
            ),
        );
    }
    if id == ALONE {
        return Fail::new(
            "disk_add.alone_failed",
            format!(
                "ALP-OS could not go on with one hard disk: {message}. Nothing was deleted from your ALP-Archive."
            ),
        );
    }
    Fail::new(
        "disk_add.failed",
        format!("The new hard disk is not used: {message}. Your ALP-Archive is as it was."),
    )
}

/// The disk that had everything missed something meanwhile ([`diskadd`]).
fn first_behind() -> Fail {
    Fail::new(
        "disk_add.behind",
        "The newest photos are only on the new hard disk. Keep both hard disks connected until ALP-OS has copied them to the other one. Then you can go back to one hard disk.",
    )
}

/// What a missing disk means while a second one is joining (`None`: not
/// joining, so the usual words hold; `Some(None)`: nothing to say here).
/// `behind`: the new disk alone has the newest files.
pub(super) fn missing_fail(
    rec: Option<&Record>,
    missing: &[String],
    degraded: bool,
    behind: bool,
) -> Option<Option<Fail>> {
    // The lost disk is out of the record: there is none to connect.
    if rec?.goes_alone() && missing.is_empty() {
        return Some(None);
    }
    let a = rec?.adding.as_ref().filter(|a| copying(a))?;
    if behind {
        // Open with both, [`alert_of`] says what to connect.
        return Some((degraded && !missing.is_empty()).then(|| {
            Fail::new(
                "disk_add.away",
                format!(
                    "The new hard disk is not connected, or cannot be read: {}. The newest photos are only on it. The others can be viewed, but new photos are not saved. Check its cable and restart ALP-OS. Do not erase it. If it is broken for good, you can go on without those photos in Settings > Backup Disk.",
                    a.name
                ),
            )
            .with_code("ALP-STO-001")
        }));
    }
    let or = if a.step == AddStep::Replace {
        "choose another hard disk"
    } else {
        "go back to one hard disk"
    };
    if missing.iter().any(|m| *m != a.name) {
        return None;
    }
    // Opened without the new disk. While it is only pulled out, everything
    // still works and [`alert_of`] says so.
    Some(degraded.then(|| {
        Fail::new(
            "disk_add.away",
            format!(
                "The new hard disk was not connected at the start, or could not be read: {}. Your photos can be viewed, but new photos are not saved. Check its cable and restart, or {or} in Settings > Backup Disk.",
                a.name
            ),
        )
        .with_code("ALP-STO-001")
    }))
}

/// The standing problem of a copy that cannot go on (`state.archive.adding`).
pub(super) fn alert_of(adding: &Value) -> Option<Value> {
    let disk = adding["disk"].as_str().unwrap_or("the new hard disk");
    // The one that has everything, and what else can be done about the new one.
    let (whole, or) = if adding["replaces"].is_null() {
        ("first", "")
    } else {
        ("other", " You can also choose another hard disk there.")
    };
    let (key, level, words) = match (adding["state"].as_str()?, adding["why"].as_str()) {
        ("repairing", why) => {
            let first = adding["first"].as_str().unwrap_or("the other hard disk");
            let newest = format!("{first} dropped out for a while, so the newest photos are only on {disk}.");
            let (level, then) = match why {
                Some("away") => ("now", "Connect both hard disks: ALP-OS then copies them. If the new one is broken for good, you can go on without those photos in Settings > Backup Disk."),
                Some("failed") => ("now", "They could not be copied to it. Save your most important files somewhere else, check its cable, then try again in Settings > Backup Disk."),
                _ => ("action", "They are copied to it now. Keep both hard disks connected."),
            };
            ("disk_add.behind", level, format!("{newest} {then}"))
        }
        ("alone", why) => {
            let first = adding["first"].as_str().unwrap_or("the hard disk that is left");
            let (key, level, words) = match why? {
                "no_room" => ("disk_add.alone_no_room", "action", format!("Your ALP-Archive goes on with one hard disk, and ALP-OS needs a little free space on it to finish: {first}. Delete some files; it goes on by itself.")),
                "damaged" => ("disk_add.alone_damaged", "now", format!("A file on {first} cannot be read, and there is no second copy. Save your most important files somewhere else now, then look at Settings > Backup Disk.")),
                "new_disk" | "other" => ("disk_add.alone_stopped", "action", "ALP-OS could not finish getting your ALP-Archive ready for one hard disk. It tries again in an hour; you can try now in Settings > Backup Disk. If new photos are not saved, restart ALP-OS.".into()),
                _ => return None,
            };
            (key, level, words)
        }
        ("away", _) => (
            "disk_add.unplugged",
            "action",
            format!("Your new hard disk is not connected: {disk}. Connect it, and copying goes on by itself. Until then your ALP-Archive has one full copy."),
        ),
        ("trouble", Some("new_disk")) => (
            "disk_add.new_disk",
            "action",
            format!("Your new hard disk does not take the copy: {disk}. Check its cable, then try again in Settings > Backup Disk.{or} Your photos are safe on the {whole} one."),
        ),
        ("trouble" | "leaving", Some("no_room")) => (
            "disk_add.no_room",
            "action",
            format!("Copying needs a little free space on your {whole} hard disk. Delete some files; it goes on by itself."),
        ),
        ("trouble" | "leaving", Some("damaged")) => (
            "disk_add.damaged",
            "now",
            format!("Copying stopped because a file on your {whole} hard disk cannot be read. Save your most important files somewhere else now, then look at Settings > Backup Disk."),
        ),
        ("trouble", _) | ("leaving", Some("new_disk" | "other")) => (
            "disk_add.stopped",
            "action",
            "Copying to your new hard disk stopped. ALP-OS tries again in an hour; you can try now in Settings > Backup Disk.".into(),
        ),
        _ => return None,
    };
    Some(super::alert(key, level, &words, Some(diskadd::CODE)))
}

pub(super) fn retry() -> Result<Response, Fail> {
    diskadd::retry();
    Ok(Response::json(200, &json!({})))
}

/// The disks for the cards: alp-installer's list with its rules for an
/// archive's disk (`page`), and what only the running system knows. Pure.
///
/// Every disk is there, one that cannot be used in grey with its reason
/// (owner 2026-12-30). Out: the disk ALP-OS runs from, a card reader without
/// a card, and the ways that belong to the setup (opening an old archive
/// again).
fn cards(
    list: &Value,
    page: &str,
    parts: &[Part],
    ours: &[String],
    needs: &Needs,
    system: &dyn Fn(&str) -> bool,
    held: &dyn Fn(&str) -> bool,
) -> Vec<Value> {
    let mut out = Vec::new();
    for d in list["disks"].as_array().into_iter().flatten() {
        let name = d["name"].as_str().unwrap_or_default();
        let own: Vec<&Part> = parts.iter().filter(|p| p.disk == name).collect();
        let size = d["size_bytes"].as_u64().unwrap_or(0);
        if name.is_empty() || size == 0 || system(name) {
            continue;
        }
        let mut offer = d["offers"][page].clone();
        let locked = |why: &str| json!({"show": "locked", "why": why});
        if own
            .iter()
            .any(|p| ours.iter().any(|o| p.partuuid.eq_ignore_ascii_case(o)))
        {
            offer = locked("this_archive");
        } else if matches!(d["kind"].as_str(), Some("usb" | "card")) && d["usb_drive"] != true {
            offer = locked("usb_stick");
        } else if own.is_empty() || !matches!(offer["show"].as_str(), Some("pick" | "locked")) {
            offer = locked(d["reason"]["key"].as_str().unwrap_or("not_usable"));
        } else if size < needs.needed_bytes {
            offer = locked("too_small");
        } else if own.iter().any(|p| p.read_only) || held(name) {
            offer = locked("in_use");
        } else if let Some(acts) = offer["actions"].as_array_mut() {
            acts.retain(|a| a["do"] != "restore");
            if acts.is_empty() {
                offer = locked("not_usable");
            } else if offer["group"] == "old_archives" {
                offer["group"] = json!("disks");
            }
        }
        let mut d = d.clone();
        d["disk_id"] = json!(archive::disk_key(name));
        d["partuuids"] = json!(own.iter().map(|p| &p.partuuid).collect::<Vec<_>>());
        d["offers"] = json!({ "full_archive": offer });
        // The archive's largest size with this disk.
        d["room_after_bytes"] = json!(needs.room_after(size));
        out.push(d);
    }
    out
}

/// Nothing at all on the disk: no partition, no file system.
fn is_empty(parts: &[&Part]) -> bool {
    parts
        .iter()
        .all(|p| p.name == p.disk && p.fs_type.is_empty() && p.label.is_empty())
}

fn holds_something(disk_id: &str) -> bool {
    let all = archive::partitions();
    let own: Vec<&Part> = archive::disk_of_id(disk_id)
        .map(|n| all.iter().filter(|p| p.disk == n).collect())
        .unwrap_or_default();
    // Not found: not known to be empty.
    own.is_empty() || !is_empty(&own) || has_marks(&own[0].disk)
}

/// Any mark on the disk itself, also a partition table without a partition
/// the system can read. `blkid` says "nothing" with exit code 2 only, but
/// also for a disk that cannot be read (ADR 0072), which counts as marked.
fn has_marks(disk: &str) -> bool {
    let dev = format!("/dev/{disk}");
    Command::new("blkid")
        .args(["-p", &dev])
        .output()
        .map_or(true, |o| o.status.code() != Some(2) || !o.stdout.is_empty())
        || !can_be_read(&dev)
}

/// Its first MiB, where the marks are.
fn can_be_read(dev: &str) -> bool {
    use std::io::Read;
    std::fs::File::open(dev)
        .and_then(|f| std::io::copy(&mut f.take(1 << 20), &mut std::io::sink()))
        .is_ok_and(|n| n > 0)
}

impl Live {
    /// Another job, or work that reads and writes the archive for long.
    fn disk_add_free(&self) -> Result<(), Fail> {
        if self.archive_busy() || immich_restore::working() || Self::copying() {
            return Err(busy());
        }
        Ok(())
    }

    pub(super) fn disk_add_look(&self) -> Result<Response, Fail> {
        let rec = pool::record();
        let why = diskadd::refusal_now();
        let mut v = json!({
            "can": why.is_none(),
            "why": why.map(|w| super::fail_json(&refused(w))),
            "words": rec.as_ref().is_some_and(|r| r.encrypted) && pool::recovery_has(),
            "passphrase": index::is_open() && (self.serious)(),
            "needed_bytes": null, "used_bytes": null, "room_bytes": null,
            "first": rec.as_ref().map(|r| r.name(0)),
            // The broken disk a new one would replace; `null`: it would be a
            // second one.
            "replaces": diskadd::replaces_now(),
            "disks": [],
        });
        if why.is_none() {
            let n = diskadd::needs().map_err(|e| {
                eprintln!("alpd: disk.add: {e}");
                refused("not_open")
            })?;
            let list = live_install::disks()?;
            v["needed_bytes"] = json!(n.needed_bytes);
            v["used_bytes"] = json!(n.used_bytes);
            v["room_bytes"] = json!(n.room_bytes);
            // From the stick, deleting Windows inside the computer shows the
            // page "starts only from the stick" first.
            let page = match self.on_stick() {
                Some(false) => "full_archive",
                _ => "live_archive",
            };
            v["disks"] = json!(cards(
                &list,
                page,
                &archive::partitions(),
                &archive::archive_partuuids(),
                &n,
                &disks::is_system,
                &|d| archive::disk_in_use(d) || archive::disk_held(d),
            ));
        }
        Ok(Response::json(200, &v))
    }

    /// The disk may be used and is big enough; its warnings.
    fn disk_add_may(
        &self,
        disk_id: &str,
        shown: &[String],
    ) -> Result<(Fit, Vec<&'static str>), Fail> {
        self.not_system_disk(disk_id)?;
        if let Some(why) = diskadd::refusal_now() {
            return Err(refused(why));
        }
        self.disk_add_free()?;
        let name = archive::disk_of_id(disk_id).unwrap_or_default().to_string();
        // First: a disk that was unplugged is told as that, not as a stick.
        let warnings = format::disk_warnings(disk_id, shown).map_err(format_refusal)?;
        if self.require_index && !disks::may_hold_copies(&[name]) {
            return Err(Fail::new("disk.stick", live_install::NO_STICK));
        }
        let fit = diskadd::check(disk_id, shown).map_err(format_refusal)?;
        if !fit.big_enough() {
            return Err(too_small(&fit));
        }
        Ok((fit, warnings))
    }

    /// The disk, and which one it would replace: another one may break between
    /// the question and the answer.
    fn disk_add_binding(&self, disk_id: &str) -> String {
        let replaces = diskadd::replaces_part_now().unwrap_or_default();
        format!("{} {replaces}", self.format_binding(disk_id))
    }

    pub(super) fn disk_add_check(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let (disk_id, shown) = disk_and_parts(&b)?;
        let (fit, warnings) = self.disk_add_may(&disk_id, &shown)?;
        let confirm = lock(&self.confirms)
            .issue(&disk_id, self.disk_add_binding(&disk_id))
            .ok_or_else(|| Fail::new("internal", "The disk could not be prepared."))?;
        Ok(Response::json(
            200,
            &json!({
                "confirm": confirm,
                "size_bytes": fit.size_bytes,
                "room_bytes": fit.room_now,
                "room_after_bytes": fit.room_after,
                "used_bytes": fit.used_bytes,
                "replaces": diskadd::replaces_now(),
                "erases": holds_something(&disk_id),
                "warnings": warnings,
            }),
        ))
    }

    pub(super) fn disk_add(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let (disk_id, shown) = disk_and_parts(&b)?;
        let text =
            |k: &str| Zeroizing::new(b.get(k).and_then(Value::as_str).unwrap_or("").to_string());
        let confirm = field(&b, "confirm")?.as_str().unwrap_or("").to_string();
        let pw = password_field(req)?;
        self.check_password(&pw)?;
        // The words are read before anything else happens to the disk.
        let typed = text("words");
        let words = if typed.trim().is_empty() {
            None
        } else {
            match recovery_input(&typed, &text("passphrase"))? {
                RecoveryInput::Secret(s) => Some(s),
                _ => return Err(failed(ADD, diskadd::WORDS_WRONG)),
            }
        };
        if words.is_none() && pool::record().is_some_and(|r| r.encrypted) && pool::recovery_has() {
            return Err(Fail::new(
                "disk_add.words_needed",
                "Type your 12 recovery words, so that they open the new hard disk too.",
            ));
        }
        if !lock(&self.confirms).take(&disk_id, &self.disk_add_binding(&disk_id), &confirm) {
            return Err(Fail::new(
                "format.confirm_stale",
                "The disk changed or too much time passed. Choose it again.",
            ));
        }
        let (_, warnings) = self.disk_add_may(&disk_id, &shown)?;
        os_erase_allowed(&warnings, &b)?;
        if holds_something(&disk_id) && b.get("erase").and_then(Value::as_bool) != Some(true) {
            return Err(Fail::new(
                "disk_add.erase",
                "There is something on this hard disk. Confirm that it may be deleted.",
            ));
        }
        let replaces = diskadd::replaces_now().is_some();
        let job = Job::start(ADD, "checking", "Checking both hard disks…", Some(0));
        {
            let mut j = lock(&self.archive_job);
            if job_slot_taken(&j) {
                return Err(busy());
            }
            *j = Some(job.clone());
        }
        let (disk, size_bytes) = disk_facts(&disk_id);
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            event(&disk, size_bytes, "started", None);
            let with = Secrets {
                password: &pw,
                words: words.as_ref().map(|w| w.as_str()),
            };
            let res = me.drive(ADD, |say| diskadd::add(&disk_id, &shown, &with, say));
            // Its end, days later, is told by diskadd.
            if let Err(job::End::Failed { code, .. }) = &res {
                event(&disk, size_bytes, "failed", Some(code.to_string()));
            }
            me.finish(&res);
            if res.is_ok() && !replaces {
                // Its database gets checksums now that a second copy can
                // repair it (immich::prepare).
                systemctl(&["try-restart", "--no-block", immich::UNIT]);
            }
        });
        Ok(Response::json(202, &json!({"job": job.json()})))
    }

    pub(super) fn disk_add_leave(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let pw = password_field(req)?;
        self.check_password(&pw)?;
        if !pool::record()
            .and_then(|r| r.adding)
            .is_some_and(|a| a.step == AddStep::Copy)
        {
            return Err(Fail::new(
                "disk_add.none",
                "No hard disk is being added now.",
            ));
        }
        self.disk_add_free()?;
        diskadd::may_leave().map_err(|e| failed(LEAVE, e))?;
        self.to_one_disk(LEAVE, "Going back to one hard disk…", || {
            diskadd::leave()?;
            diskadd::reopen();
            if archive::is_open() {
                diskadd::left()
            } else {
                Err(NOT_OPEN.into())
            }
        })
    }

    pub(super) fn disk_alone(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let pw = password_field(req)?;
        self.check_password(&pw)?;
        let b = body(req)?;
        // The newest photos are only on the disk that is gone, and the person
        // said that they may be lost.
        let accept = b.get("accept_loss").and_then(Value::as_bool) == Some(true);
        if let Some(why) = diskadd::refusal_now().filter(|_| !accept) {
            return Err(refused(why));
        }
        let lost = field(&b, "lost")?.as_str().unwrap_or("").to_string();
        let now = if accept {
            diskadd::lose_part_now()
        } else {
            diskadd::replaces_part_now()
        };
        // Another disk may have broken since the screen asked, or come back.
        if now.is_none_or(|p| p != lost) {
            return Err(Fail::new(
                "disk_add.disks_changed",
                "The hard disks of your ALP-Archive changed meanwhile. Nothing was done. Please look at them again.",
            ));
        }
        self.disk_add_free()?;
        self.to_one_disk(ALONE, "Going on with one hard disk…", move || {
            if accept {
                let before = diskadd::lose(&lost)?;
                diskadd::lost(&before, diskadd::reopen())?;
            } else {
                diskadd::alone(&lost)?;
                diskadd::reopen();
                diskadd::left()?;
            }
            if archive::is_open() && !pool::is_degraded() {
                Ok(())
            } else {
                Err(NOT_OPEN.into())
            }
        })
    }

    /// The job `id`: `work` writes the record and opens the archive again.
    fn to_one_disk(
        self: &Arc<Self>,
        id: &'static str,
        words: &str,
        work: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) -> Result<Response, Fail> {
        let job = Job::start(id, "reopening", words, None);
        {
            let mut j = lock(&self.archive_job);
            if job_slot_taken(&j) {
                return Err(busy());
            }
            *j = Some(job.clone());
        }
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let res = me.drive(id, |_| {
                work().map_err(|e| job::End::failed(diskadd::CODE, "reopening", e))
            });
            me.finish(&res);
        });
        Ok(Response::json(202, &json!({"job": job.json()})))
    }

    /// Background: copying to a second disk, for as long as one is joining.
    pub(super) fn watch_disk_add(self: &Arc<Self>) {
        if !self.require_index {
            return;
        }
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(diskadd::EVERY);
                let working = me.archive_busy() || immich_restore::working() || Self::copying();
                // Not while a job begun since then needs the archive.
                if !diskadd::tick(working) {
                    continue;
                }
                if me.archive_busy() {
                    diskadd::put_off();
                } else {
                    diskadd::reopen();
                    // Phones and the gallery come back by themselves; give
                    // them a moment before the next look.
                    std::thread::sleep(Duration::from_secs(10));
                }
            }
        });
    }
}

fn event(disk: &str, size_bytes: u64, result: &'static str, code: Option<String>) {
    use alp_live::events;
    events::record(events::Event {
        at: events::now(),
        kind: ADD,
        disk: disk.to_string(),
        size_bytes,
        mode: None,
        fs: None,
        result,
        code,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use alp_live::pool::Adding;

    fn part(disk: &str, n: u32, partuuid: &str, fs: &str) -> Part {
        Part {
            name: if n == 0 {
                disk.into()
            } else {
                format!("{disk}{n}")
            },
            disk: disk.into(),
            partuuid: partuuid.into(),
            fs_type: fs.into(),
            ..Part::default()
        }
    }

    fn disk(name: &str, kind: &str, tb: u64, offer: Value) -> Value {
        json!({"name": name, "model": name, "kind": kind, "size_bytes": tb * 1_000_000_000_000,
               "offers": {"full_archive": offer, "restore": {"show": "pick"}}})
    }

    fn pick(acts: Value) -> Value {
        json!({"show": "pick", "group": "disks", "actions": acts})
    }

    #[test]
    fn a_disk_that_cannot_be_read_is_not_empty() {
        let f = std::env::temp_dir().join(format!("alp-disk-read-{}", std::process::id()));
        std::fs::write(&f, [0; 512]).unwrap();
        assert!(can_be_read(f.to_str().unwrap()));
        let _ = std::fs::remove_file(&f);
        assert!(!can_be_read(f.to_str().unwrap()));
        // Opens, but every read fails.
        assert!(!can_be_read(std::env::temp_dir().to_str().unwrap()));
    }

    #[test]
    fn the_cards_offer_only_disks_that_may_join() {
        let wiz = json!(["popup", "stop", "last_chance"]);
        let mut usb_hdd = disk("sdn", "usb", 4, pick(json!([{"do": "use"}])));
        usb_hdd["usb_drive"] = json!(true);
        let list = json!({"disks": [
            disk("sda", "ssd", 1, pick(json!([{"do": "use"}]))),
            disk("sdb", "hdd", 2, pick(json!([{"do": "use"}]))),
            disk("sdc", "hdd", 2, pick(json!([{"do": "delete", "loss": "files", "confirm": wiz}]))),
            disk("sdd", "usb", 2, pick(json!([{"do": "use"}]))),
            disk("sde", "hdd", 1, pick(json!([{"do": "use"}]))),
            disk("sdf", "hdd", 4, json!({"show": "pick", "group": "old_archives",
                "actions": [{"do": "restore"}, {"do": "destroy", "confirm": wiz}]})),
            disk("sdg", "hdd", 4, pick(json!([{"do": "use"}]))),
            disk("sdh", "hdd", 4, json!({"show": "locked", "why": "holds_windows"})),
            disk("sdi", "hdd", 4, Value::Null),
            disk("sdj", "card", 0, Value::Null),
            usb_hdd,
            disk("sdk", "hdd", 4, json!({"show": "hidden"})),
            disk("sdl", "hdd", 4, pick(json!([{"do": "use"}]))),
            json!({"name": "sdm", "kind": "hdd", "size_bytes": 4_000_000_000_000u64,
                "reason": {"key": "read_only"}, "offers": {"full_archive": {"show": "hidden"}}}),
        ]});
        let parts: Vec<Part> = [
            "sda", "sdb", "sdc", "sdd", "sde", "sdf", "sdg", "sdh", "sdi", "sdk", "sdn",
        ]
        .iter()
        .map(|d| part(d, 1, &format!("u-{d}"), "ext4"))
        .collect();
        let got = cards(
            &list,
            "full_archive",
            &parts,
            &["U-SDB".into()],
            &Needs::of(1_500_000_000_000, 3_000_000_000_000),
            &|d| d == "sda",
            &|d| d == "sdg",
        );
        let of = |n: &str| {
            got.iter()
                .find(|d| d["name"] == n)
                .map(|d| d["offers"]["full_archive"].clone())
        };
        // ALP-OS' own disk and an empty card reader: not there.
        for gone in ["sda", "sdj"] {
            assert_eq!(of(gone), None, "{gone}");
        }
        // Every other disk is, in grey with its reason when it cannot join:
        // sdl has no partition the system can read.
        let why = |n: &str| of(n).unwrap()["why"].as_str().map(str::to_string);
        assert_eq!(why("sdd").as_deref(), Some("usb_stick"));
        // A USB disk that answered as a hard disk or SSD may join.
        assert_eq!(of("sdn").unwrap()["show"], "pick");
        for no in ["sdi", "sdk", "sdl"] {
            assert_eq!(why(no).as_deref(), Some("not_usable"), "{no}");
        }
        assert_eq!(why("sdm").as_deref(), Some("read_only"));
        assert_eq!(why("sdb").as_deref(), Some("this_archive"));
        assert_eq!(why("sde").as_deref(), Some("too_small"));
        assert_eq!(why("sdg").as_deref(), Some("in_use"));
        assert_eq!(why("sdh").as_deref(), Some("holds_windows"));
        // What the archive could hold with it: never more than the disk that
        // has everything.
        let after = |n: &str| {
            let d = got.iter().find(|d| d["name"] == n).unwrap();
            d["room_after_bytes"].as_u64().unwrap() / 1_000_000_000_000
        };
        assert_eq!((after("sdc"), after("sdf")), (2, 3));
        // Files on it: every warning page stays.
        assert_eq!(of("sdc").unwrap()["actions"][0]["confirm"], wiz);
        // An old archive can only be deleted here, with every warning.
        let old = of("sdf").unwrap();
        assert_eq!(old["actions"], json!([{"do": "destroy", "confirm": wiz}]));
        assert_eq!(
            got.iter().find(|d| d["name"] == "sdc").unwrap()["partuuids"],
            json!(["u-sdc"])
        );
    }

    #[test]
    fn from_the_stick_windows_goes_only_after_the_page_about_the_stick() {
        let warn = json!([{"do": "delete", "loss": "windows",
            "confirm": ["live_stick_only", "popup", "stop", "last_chance"]}]);
        let list = json!({"disks": [{"name": "sdb", "kind": "ssd", "size_bytes": 9,
            "offers": {"live_archive": pick(warn.clone()), "full_archive": pick(json!([]))}}]});
        let got = cards(
            &list,
            "live_archive",
            &[part("sdb", 1, "u", "ntfs")],
            &[],
            &Needs::of(1, 1),
            &|_| false,
            &|_| false,
        );
        assert_eq!(got[0]["offers"]["full_archive"]["actions"], warn);
    }

    #[test]
    fn only_a_disk_without_anything_counts_as_empty() {
        assert!(is_empty(&[&part("sda", 0, "disk-sda", "")]));
        assert!(!is_empty(&[&part("sda", 0, "disk-x", "ext4")]));
        assert!(!is_empty(&[&part("sda", 1, "u", "")]));
    }

    #[test]
    fn a_size_is_never_rounded_down() {
        assert_eq!(size_words(1), "1 GB");
        assert_eq!(size_words(1_500_000_000_001), "1.6 TB");
        assert_eq!(size_words(2_000_000_000_000), "2.0 TB");
    }

    fn joining(step: AddStep) -> Record {
        Record {
            fs_uuid: "f".into(),
            data_profile: "single".into(),
            members: vec!["a".into(), "b".into()],
            names: vec!["Old".into(), "New".into()],
            encrypted: false,
            lost: 0,
            adding: Some(Adding {
                part: "b".into(),
                name: "New".into(),
                step,
                missed: false,
                out: false,
                replaces: (step == AddStep::Replace).then(|| "Broken".into()),
            }),
        }
    }

    #[test]
    fn a_missing_new_disk_has_words_of_its_own() {
        let r = joining(AddStep::Copy);
        assert_eq!(holds_all(Some(&r)), ["Old"]);
        assert_eq!(holds_all(Some(&joining(AddStep::Check))), ["Old", "New"]);
        let new = ["New".to_string()];
        assert_eq!(missing_fail(Some(&r), &new, false, false), Some(None));
        let f = missing_fail(Some(&r), &new, true, false).flatten().unwrap();
        assert_eq!(f.key, "disk_add.away");
        assert!(f.message.contains("one hard disk"));
        // The first disk away, or no disk joining: the usual words.
        assert_eq!(missing_fail(Some(&r), &["Old".into()], true, false), None);
        assert_eq!(missing_fail(None, &new, true, false), None);
        let r = joining(AddStep::Check);
        assert_eq!(missing_fail(Some(&r), &new, true, false), None);
        // Going on alone: the lost disk is not one to connect any more, but
        // the good one is.
        let r = Record {
            members: vec!["a".into()],
            names: vec!["Old".into()],
            ..joining(AddStep::Alone)
        };
        assert_eq!(missing_fail(Some(&r), &[], true, false), Some(None));
        assert_eq!(missing_fail(Some(&r), &["Old".into()], true, false), None);
        // One that replaces a broken disk: there is no way back to it.
        let r = joining(AddStep::Replace);
        assert_eq!(holds_all(Some(&r)), ["Old"]);
        let f = missing_fail(Some(&r), &new, true, false).flatten().unwrap();
        assert!(f.message.contains("choose another hard disk"), "{f:?}");
        assert!(!f.message.contains("go back"), "{f:?}");
        // The first one missed what the new one has: nothing is offered that
        // gives the new one away.
        for step in [AddStep::Copy, AddStep::Replace] {
            let r = joining(step);
            let f = missing_fail(Some(&r), &new, true, true).flatten().unwrap();
            assert!(f.message.contains("only on it"), "{f:?}");
            assert!(!f.message.contains("go back") && !f.message.contains("choose"));
            let first = ["Old".to_string()];
            assert_eq!(missing_fail(Some(&r), &first, false, true), Some(None));
        }
    }

    #[test]
    fn a_first_disk_that_is_behind_is_never_called_safe() {
        for why in [Value::Null, json!("away"), json!("failed")] {
            for replaces in [Value::Null, json!("B")] {
                let a = json!({"state": "repairing", "why": why, "disk": "New",
                    "first": "Old", "replaces": replaces});
                let v = alert_of(&a).unwrap();
                assert_eq!(v["key"], "disk_add.behind");
                let said = v.to_string();
                assert!(said.contains("only on New"), "{said}");
                assert!(!said.contains("safe") && !said.contains("choose another"));
            }
        }
        assert_eq!(failed(LEAVE, diskadd::FIRST_BEHIND).key, "disk_add.behind");
    }

    /// Every reason of [`diskadd::refusal`] that has words of its own.
    #[test]
    fn a_refused_replacement_says_what_to_do() {
        for why in [
            "alone",
            "connected_again",
            "older_copy",
            "copy_unknown",
            "two_disks",
        ] {
            let f = refused(why);
            assert_eq!(f.key, format!("disk_add.{why}"));
        }
        assert!(refused("older_copy").message.contains("copy your photos"));
        assert_eq!(
            failed(ADD, diskadd::JOINS_LATER).key,
            "disk_add.joins_later"
        );
        // Chosen and written down: not "could not go on".
        for job in [LEAVE, ALONE] {
            assert_eq!(failed(job, NOT_OPEN).key, "disk_add.one_later");
        }
    }

    #[test]
    fn a_copy_that_cannot_go_on_is_told() {
        let a =
            |state: &str, why: Value| alert_of(&json!({"state": state, "why": why, "disk": "New"}));
        assert_eq!(a("away", Value::Null).unwrap()["key"], "disk_add.unplugged");
        assert_eq!(a("trouble", json!("damaged")).unwrap()["level"], "now");
        let new = json!({"state": "trouble", "why": "new_disk", "disk": "New", "replaces": "B"});
        let said = alert_of(&new).unwrap().to_string();
        assert!(
            said.contains("choose another") && said.contains("the other one"),
            "{said}"
        );
        assert_eq!(
            a("trouble", json!("other")).unwrap()["key"],
            "disk_add.stopped"
        );
        for ok in [
            "copying",
            "paused",
            "starting",
            "checking",
            "reopening",
            "closed",
        ] {
            assert!(a(ok, Value::Null).is_none(), "{ok}");
        }
        // One copy only, and no new disk: never the words of a second one.
        for why in ["no_room", "damaged", "other", "new_disk"] {
            let v = json!({"state": "alone", "why": why, "disk": "Broken", "first": "Good"});
            let said = alert_of(&v).unwrap().to_string();
            assert!(said.contains("disk_add.alone_"), "{said}");
            assert!(!said.contains("safe") && !said.contains("new hard disk"));
            assert!(!said.contains("Broken"), "{said}");
        }
        assert!(a("alone", Value::Null).is_none());
        assert!(a("alone", json!("closed")).is_none());
        assert!(a("paused", json!("busy")).is_none());
        assert!(a("leaving", json!("work")).is_none());
        assert!(alert_of(&Value::Null).is_none());
    }
}
