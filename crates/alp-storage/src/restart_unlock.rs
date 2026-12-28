// SPDX-License-Identifier: AGPL-3.0-or-later
//! The archive opens by itself after a planned restart (ADR 0053, owner
//! option E). Only cryptsetup does cryptography here; this module decides
//! when a key slot of the index is made, used and removed.
//!
//! - Slot [`AUTH_SLOT`] (permanent): a random key kept inside the index
//!   (the caller stores it), made once with the typed password as proof. It
//!   only authorises the one-time slot.
//! - Slot [`ONCE_SLOT`] (one restart): a fresh random key, made at the end
//!   of a planned restart. Its key waits in a ticket file on the plain state
//!   partition until the next start, which rewrites the ticket without the
//!   key first, opens the index with that slot only, then removes the slot
//!   and the ticket, whether the open worked or not.
//!
//! Every key reaches cryptsetup on stdin (never argv, the environment or a
//! log). The ticket is written atomically (temporary file, fsync, rename,
//! fsync of the folder), so a power cut leaves the old or the new ticket.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use alp_crypto::keys::{UNLOCK_KEY_HEX, UnlockKey};
use alp_hw::{HwError, Result};
use zeroize::Zeroizing;

use crate::pool::{Out, Run, keyslots};

/// The permanent restart slot of the index.
pub const AUTH_SLOT: u8 = 30;
/// The one-time slot of a planned restart (LUKS2's last slot).
pub const ONCE_SLOT: u8 = 31;
/// A ticket older than this is never used (the restart did not happen in
/// time, or the computer stayed off).
pub const MAX_AGE_SECS: u64 = 600;
/// A start whose clock is this much behind the ticket's time still counts
/// (a hardware clock a little slow); more is refused.
pub const CLOCK_SLACK_SECS: u64 = 120;

const CODE: &str = "ALP-STO-005";
/// The typed password and the restart keys only: never a token plugin.
pub(crate) const NO_TOKENS: &str = "--disable-external-tokens";
const MAGIC: &str = "alp-restart-unlock 1";
/// Random 256-bit keys need no stretching (spec block 5: keyfile slots need
/// no expensive KDF); cryptsetup's minimum for PBKDF2.
pub(crate) const CHEAP_KDF: [&str; 4] = ["--pbkdf", "pbkdf2", "--pbkdf-force-iterations", "1000"];

/// This start: its boot id and the wall clock in seconds since 1970.
#[derive(Debug, Clone)]
pub struct Clock {
    pub boot: String,
    pub secs: u64,
}

/// What the next start found.
#[derive(Debug, PartialEq, Eq)]
pub enum Taken {
    /// No ticket.
    Nothing,
    /// A ticket of this same boot that is still in time: the restart is on
    /// its way (alpd started again before it); `left` seconds until it
    /// must be removed.
    NotYet { left: u64 },
    /// The index is open (the caller mounts it).
    Opened,
    /// The ticket was not used, and why (no key, out of time, another
    /// index, cryptsetup refused). The screen asks for the password.
    NotUsed(String),
}

/// [`take`]'s answer: what happened, and a cleanup that did not finish
/// (the keyless ticket then stays and the next start tries again).
#[derive(Debug, PartialEq, Eq)]
pub struct Outcome {
    pub taken: Taken,
    pub cleanup: Option<String>,
}

struct Ticket {
    uuid: String,
    boot: String,
    at: u64,
    key: Option<UnlockKey>,
}

fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

fn fail(what: &str, out: &Out) -> HwError {
    HwError {
        code: CODE,
        detail: format!("{what}: {}", out.stderr.trim()),
    }
}

fn error(detail: impl Into<String>) -> HwError {
    HwError {
        code: CODE,
        detail: detail.into(),
    }
}

/// A wiped buffer with room for `cap` bytes from the start: filling it up
/// to `cap` never moves it (a move would leave an unwiped copy behind).
pub(crate) fn secret_buf(cap: usize) -> Zeroizing<Vec<u8>> {
    Zeroizing::new(Vec::with_capacity(cap))
}

/// Append `key`'s text form (64 bytes) to `buf`, within its capacity.
pub(crate) fn push_hex(buf: &mut Zeroizing<Vec<u8>>, key: &UnlockKey) {
    debug_assert!(
        buf.capacity() - buf.len() >= UNLOCK_KEY_HEX,
        "would reallocate"
    );
    // Writing to a Vec cannot fail.
    let _ = key.write_hex(&mut **buf);
}

pub(crate) fn hex(key: &UnlockKey) -> Zeroizing<Vec<u8>> {
    let mut buf = secret_buf(UNLOCK_KEY_HEX);
    push_hex(&mut buf, key);
    buf
}

/// cryptsetup's exit code for "no key available with this passphrase"
/// (the same test as `index::wrong_or`; never its English text).
pub(crate) const WRONG_KEY: i32 = 2;

/// The LUKS UUID of `dev` (the ticket names the index it belongs to).
fn luks_uuid(r: &mut dyn Run, dev: &str) -> Result<String> {
    let out = r.run("cryptsetup", &owned(&["luksUUID", dev]), None);
    let uuid = out.stdout.trim();
    if !out.ok || uuid.is_empty() {
        return Err(fail(&format!("luksUUID {dev}"), &out));
    }
    Ok(uuid.to_string())
}

/// Does `key` open `slot` of `dev`? Nothing is opened. An empty slot is
/// "no" without asking cryptsetup (it answers that with exit code 1, like
/// a wrong parameter).
pub(crate) fn opens(r: &mut dyn Run, dev: &str, slot: u8, key: &UnlockKey) -> Result<bool> {
    if !keyslots(r, dev)?.contains(&slot) {
        return Ok(false);
    }
    let out = r.run(
        "cryptsetup",
        &owned(&[
            "open",
            "--test-passphrase",
            NO_TOKENS,
            &format!("--key-slot={slot}"),
            "--key-file=-",
            &format!("--keyfile-size={UNLOCK_KEY_HEX}"),
            dev,
        ]),
        Some(&hex(key)),
    );
    if out.ok {
        Ok(true)
    } else if out.code == Some(WRONG_KEY) {
        Ok(false)
    } else {
        Err(fail(&format!("test {dev} slot {slot}"), &out))
    }
}

/// Is the restart slot made, and does `auth` (the key kept in the index)
/// open it?
pub fn auth_ready(r: &mut dyn Run, dev: &str, auth: &UnlockKey) -> Result<bool> {
    opens(r, dev, AUTH_SLOT, auth)
}

/// Make the restart slot with `auth`, proven by the typed `password` (both
/// on stdin: the password first, `--keyfile-size` bytes, then the new key
/// as one line). Only into a free slot: an existing slot 30 is never
/// replaced. The caller stored `auth` inside the index first.
pub fn add_auth(r: &mut dyn Run, dev: &str, password: &str, auth: &UnlockKey) -> Result<()> {
    if password.is_empty() {
        return Err(error("the password is empty"));
    }
    if keyslots(r, dev)?.contains(&AUTH_SLOT) {
        return Err(error(format!(
            "key slot {AUTH_SLOT} of {dev} is in use already"
        )));
    }
    let mut input = secret_buf(password.len() + UNLOCK_KEY_HEX + 1);
    input.extend_from_slice(password.as_bytes());
    push_hex(&mut input, auth);
    input.push(b'\n');
    let mut args = owned(&[
        "luksAddKey",
        "--batch-mode",
        "--force-password",
        NO_TOKENS,
        "--key-file=-",
        &format!("--keyfile-size={}", password.len()),
        &format!("--new-key-slot={AUTH_SLOT}"),
    ]);
    args.extend(owned(&CHEAP_KDF));
    args.push(dev.to_string());
    let out = r.run("cryptsetup", &args, Some(&input));
    if !out.ok {
        return Err(fail(&format!("luksAddKey {dev} slot {AUTH_SLOT}"), &out));
    }
    Ok(())
}

/// Remove restart slot 30 with the typed `password` as proof (cryptsetup
/// checks it against the other slots, also in batch mode: checked with
/// 2.7.5). Not there: nothing to do.
pub fn remove_auth(r: &mut dyn Run, dev: &str, password: &str) -> Result<()> {
    if !keyslots(r, dev)?.contains(&AUTH_SLOT) {
        return Ok(());
    }
    let out = r.run(
        "cryptsetup",
        &owned(&[
            "luksKillSlot",
            "--batch-mode",
            NO_TOKENS,
            "--key-file=-",
            &format!("--keyfile-size={}", password.len()),
            dev,
            &AUTH_SLOT.to_string(),
        ]),
        Some(password.as_bytes()),
    );
    if !out.ok {
        return Err(fail(&format!("luksKillSlot {dev} {AUTH_SLOT}"), &out));
    }
    Ok(())
}

/// After the typed `password` opened the index: make sure slot 30 opens
/// with the key kept in the index. `stored`: that key, if any; `store`
/// keeps a new key inside the index (atomically). Order, so the kept key
/// never stops matching a slot 30 that holds it:
/// - slot 30 opens with `stored`: nothing to do (`Ok(false)`);
/// - slot 30 holds another key (a kept key lost or damaged): it is
///   removed first, with the password as proof (slots 30 and 31 are
///   ALP-OS's, ADR 0053);
/// - then a new key is stored, then slot 30 is made with it (`Ok(true)`).
///   A power cut between the two leaves a key without a slot: made again
///   next time.
pub fn ensure_auth(
    r: &mut dyn Run,
    dev: &str,
    password: &str,
    stored: Option<&UnlockKey>,
    store: &mut dyn FnMut(&UnlockKey) -> std::result::Result<(), String>,
) -> Result<bool> {
    if password.is_empty() {
        return Err(error("the password is empty"));
    }
    if keyslots(r, dev)?.contains(&AUTH_SLOT) {
        if let Some(k) = stored
            && opens(r, dev, AUTH_SLOT, k)?
        {
            return Ok(false);
        }
        remove_auth(r, dev, password)?;
    }
    let key = UnlockKey::generate().map_err(|e| error(e.to_string()))?;
    store(&key).map_err(|e| error(format!("the restart key: {e}")))?;
    add_auth(r, dev, password, &key)?;
    Ok(true)
}

/// Before a planned restart: make the one-time slot and its ticket. The
/// ticket is written first (so a slot 31 of ours always has one), then the
/// slot; if the slot cannot be made, the ticket is removed. A slot 31 that
/// no ticket of this index claims is not ours: nothing is armed then.
pub fn arm(
    r: &mut dyn Run,
    dev: &str,
    ticket: &Path,
    auth: &UnlockKey,
    clock: &Clock,
) -> Result<()> {
    // A leftover of an earlier restart that never happened.
    disarm(r, dev, ticket)?;
    if keyslots(r, dev)?.contains(&ONCE_SLOT) {
        return Err(error(format!(
            "key slot {ONCE_SLOT} of {dev} is used by something ALP-OS did not make"
        )));
    }
    if !auth_ready(r, dev, auth)? {
        return Err(error(
            "the restart slot is not made yet (the password was not typed since this version)",
        ));
    }
    let uuid = luks_uuid(r, dev)?;
    // A ticket without a boot id or UUID could never be used, and would
    // leave slot 31 alive with its key on disk (review 2026-12-22).
    if clock.boot.trim().is_empty() || uuid.trim().is_empty() {
        return Err(error(
            "the boot id or the index's UUID is unknown; not armed",
        ));
    }
    let key = UnlockKey::generate().map_err(|e| error(e.to_string()))?;
    let t = Ticket {
        uuid,
        boot: clock.boot.clone(),
        at: clock.secs,
        key: Some(key),
    };
    write_ticket(ticket, &t).map_err(|e| error(format!("the ticket: {e}")))?;
    let mut input = secret_buf(2 * UNLOCK_KEY_HEX + 1);
    push_hex(&mut input, auth);
    if let Some(k) = &t.key {
        push_hex(&mut input, k);
    }
    input.push(b'\n');
    let mut args = owned(&[
        "luksAddKey",
        "--batch-mode",
        "--force-password",
        NO_TOKENS,
        "--key-file=-",
        &format!("--keyfile-size={UNLOCK_KEY_HEX}"),
        &format!("--key-slot={AUTH_SLOT}"),
        &format!("--new-key-slot={ONCE_SLOT}"),
    ]);
    args.extend(owned(&CHEAP_KDF));
    args.push(dev.to_string());
    let out = r.run("cryptsetup", &args, Some(&input));
    if !out.ok {
        let _ = remove_ticket(ticket);
        return Err(fail(&format!("luksAddKey {dev} slot {ONCE_SLOT}"), &out));
    }
    Ok(())
}

/// At start, before the password is asked: use a ticket of the previous
/// boot once (see the module text). `mapper` is the index's mapping name;
/// the caller made sure it is not open yet.
pub fn take(r: &mut dyn Run, dev: &str, mapper: &str, ticket: &Path, clock: &Clock) -> Outcome {
    let done = |taken| Outcome {
        taken,
        cleanup: None,
    };
    let t = match read_ticket(ticket) {
        Ok(None) => return done(Taken::Nothing),
        Ok(Some(t)) => t,
        Err(e) => {
            // Not readable: the ticket goes, and slot 31 too (reserved for
            // this, ADR 0053), so a key left in old blocks is worthless
            // (review 2026-12-22). Never the last slot (`kill_once`).
            // Both are tried, whatever the other said.
            let left = [
                remove_ticket(ticket).err(),
                kill_once(r, dev).err().map(|e| e.detail),
            ];
            let left: Vec<String> = left.into_iter().flatten().collect();
            let cleanup = (!left.is_empty()).then(|| left.join("; "));
            return Outcome {
                taken: Taken::NotUsed(format!("the ticket could not be read: {e}")),
                cleanup,
            };
        }
    };
    if t.boot == clock.boot {
        let deadline = t.at.saturating_add(MAX_AGE_SECS);
        // A clock moved back past the slack (review 2026-12-22) counts as
        // out of time; the wait is never longer than the time limit.
        let future = t.at > clock.secs.saturating_add(CLOCK_SLACK_SECS);
        if clock.secs < deadline && !future {
            return done(Taken::NotYet {
                left: (deadline - clock.secs).min(MAX_AGE_SECS),
            });
        }
        return Outcome {
            taken: Taken::NotUsed("the planned restart did not happen in time".into()),
            cleanup: disarm(r, dev, ticket).err().map(|e| e.detail),
        };
    }
    // The next start: the key leaves the file before anything is tried.
    let spent = Ticket {
        uuid: t.uuid.clone(),
        boot: t.boot.clone(),
        at: t.at,
        key: None,
    };
    if let Err(e) = write_ticket(ticket, &spent) {
        // Then the whole file goes (with the key), and slot 31 too, so the
        // key in old blocks is worthless (review 2026-12-22).
        // Only when it is this index's: a ticket of another one says nothing
        // about slot 31 here (K093-01).
        let ours = luks_uuid(r, dev).is_ok_and(|u| u == t.uuid);
        let killed = ours
            .then(|| kill_once(r, dev).err().map(|k| k.detail))
            .flatten();
        let cleanup = remove_ticket(ticket)
            .err()
            .map(|r| format!("{e}; {r}"))
            .or(Some(format!("the ticket could not be rewritten: {e}")))
            .map(|c| killed.map_or(c.clone(), |k| format!("{c}; {k}")));
        return Outcome {
            taken: Taken::NotUsed("the ticket could not be rewritten".into()),
            cleanup,
        };
    }
    match luks_uuid(r, dev) {
        Ok(u) if u == t.uuid => {}
        Ok(_) => {
            return Outcome {
                taken: Taken::NotUsed("the ticket belongs to another index".into()),
                cleanup: remove_ticket(ticket).err(),
            };
        }
        Err(e) => {
            return Outcome {
                taken: Taken::NotUsed(e.detail),
                cleanup: Some("the keyless ticket stays for the next start".into()),
            };
        }
    }
    let in_time =
        clock.secs.saturating_add(CLOCK_SLACK_SECS) >= t.at && clock.secs <= t.at + MAX_AGE_SECS;
    let taken = match &t.key {
        None => Taken::NotUsed("the ticket was used at an earlier start".into()),
        Some(_) if !in_time => Taken::NotUsed(format!(
            "the ticket is out of time ({} s old)",
            i128::from(clock.secs) - i128::from(t.at)
        )),
        Some(k) => {
            let out = r.run(
                "cryptsetup",
                &owned(&[
                    "open",
                    NO_TOKENS,
                    &format!("--key-slot={ONCE_SLOT}"),
                    "--key-file=-",
                    &format!("--keyfile-size={UNLOCK_KEY_HEX}"),
                    dev,
                    mapper,
                ]),
                Some(&hex(k)),
            );
            if out.ok {
                Taken::Opened
            } else {
                Taken::NotUsed(fail("open", &out).detail)
            }
        }
    };
    drop(t);
    let cleanup = kill_once(r, dev)
        .and_then(|()| remove_ticket(ticket).map_err(error))
        .err()
        .map(|e| e.detail);
    Outcome { taken, cleanup }
}

/// Seconds until a ticket of this same boot runs out (the restart is on its
/// way); None for no ticket, another boot's, or one out of time.
pub fn pending(ticket: &Path, clock: &Clock) -> Option<u64> {
    let t = read_ticket(ticket).ok()??;
    let deadline = t.at.saturating_add(MAX_AGE_SECS);
    let future = t.at > clock.secs.saturating_add(CLOCK_SLACK_SECS);
    (t.boot == clock.boot && clock.secs < deadline && !future)
        .then(|| (deadline - clock.secs).min(MAX_AGE_SECS))
}

/// Remove an armed one-time unlock that will not be used: the key leaves
/// the ticket first, then slot 31 (only when the ticket names this index),
/// then the ticket. No ticket: nothing to do (a slot 31 is not ours then).
pub fn disarm(r: &mut dyn Run, dev: &str, ticket: &Path) -> Result<()> {
    let t = match read_ticket(ticket) {
        Ok(None) => return Ok(()),
        Ok(Some(t)) => t,
        Err(_) => return remove_ticket(ticket).map_err(error),
    };
    if t.key.is_some() {
        let spent = Ticket {
            uuid: t.uuid.clone(),
            boot: t.boot.clone(),
            at: t.at,
            key: None,
        };
        if write_ticket(ticket, &spent).is_err() {
            remove_ticket(ticket).map_err(error)?;
            return Err(error(
                "the ticket could not be rewritten; slot 31 is left (unused)",
            ));
        }
    }
    match luks_uuid(r, dev) {
        Ok(u) if u == t.uuid => kill_once(r, dev)?,
        Ok(_) => {}
        Err(e) => {
            // Not an index we can read (gone, or no longer encrypted): the
            // ticket goes; a slot 31 left behind is removed at the next
            // password sign-in (`clear_orphan`).
            let _ = remove_ticket(ticket);
            return Err(e);
        }
    }
    remove_ticket(ticket).map_err(error)
}

/// After the typed password opened the index: a slot 31 that no ticket
/// claims (a ticket lost or damaged) would block every later restart. Slots
/// 30 and 31 are reserved for this (ADR 0053), so it is removed then.
pub fn clear_orphan(r: &mut dyn Run, dev: &str, ticket: &Path) -> Result<()> {
    match ticket.try_exists() {
        Ok(true) => Ok(()),
        Ok(false) => kill_once(r, dev),
        // Not known: the ticket may be there and claim it.
        Err(e) => Err(error(format!("the ticket: {e}"))),
    }
}

/// Remove slot 31 if it is in use, never the last slot of the index.
fn kill_once(r: &mut dyn Run, dev: &str) -> Result<()> {
    let used = keyslots(r, dev)?;
    if !used.contains(&ONCE_SLOT) {
        return Ok(());
    }
    if used.len() < 2 {
        return Err(error(format!(
            "key slot {ONCE_SLOT} is the only key slot of {dev}; not removed"
        )));
    }
    let out = r.run(
        "cryptsetup",
        &owned(&["luksKillSlot", "--batch-mode", dev, &ONCE_SLOT.to_string()]),
        None,
    );
    if !out.ok {
        return Err(fail(&format!("luksKillSlot {dev} {ONCE_SLOT}"), &out));
    }
    Ok(())
}

// ------------------------------------------------------------- the ticket

fn write_ticket(path: &Path, t: &Ticket) -> std::io::Result<()> {
    // One writer at a time: two would share the temporary file's name.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = path.parent().unwrap_or(Path::new("/"));
    std::fs::create_dir_all(dir)?;
    // Room for the lines and the key from the start (see `secret_buf`).
    let mut body = secret_buf(256 + t.uuid.len() + t.boot.len());
    write!(
        body,
        "{MAGIC}\nuuid={}\nboot={}\nat={}\n",
        t.uuid, t.boot, t.at
    )?;
    if let Some(k) = &t.key {
        body.extend_from_slice(b"key=");
        push_hex(&mut body, k);
        body.push(b'\n');
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.tmp"));
    let _ = std::fs::remove_file(&tmp);
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(&body)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    std::fs::File::open(dir)?.sync_all()
}

fn remove_ticket(path: &Path) -> std::result::Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("the ticket could not be removed: {e}")),
    }
    let dir = path.parent().unwrap_or(Path::new("/"));
    let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
    Ok(())
}

/// Bytes a ticket has at most.
const TICKET_MAX: usize = 4096;

fn read_ticket(path: &Path) -> std::result::Result<Option<Ticket>, String> {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    // A ticket has some 250 bytes; the buffer never grows (see `secret_buf`).
    let mut raw = secret_buf(TICKET_MAX + 1);
    std::io::Read::read_to_end(
        &mut std::io::Read::take(file, TICKET_MAX as u64 + 1),
        &mut raw,
    )
    .map_err(|e| e.to_string())?;
    if raw.len() > TICKET_MAX {
        return Err("too long for a ticket".into());
    }
    let text = std::str::from_utf8(&raw).map_err(|_| "not a text".to_string())?;
    let mut lines = text.lines();
    if lines.next() != Some(MAGIC) {
        return Err("not a ticket".into());
    }
    let (mut uuid, mut boot, mut at, mut key) = (None, None, None, None);
    for line in lines {
        match line.split_once('=') {
            Some(("uuid", v)) if !v.is_empty() => uuid = Some(v.to_string()),
            Some(("boot", v)) if !v.is_empty() => boot = Some(v.to_string()),
            Some(("at", v)) => at = v.parse::<u64>().ok(),
            Some(("key", v)) => {
                key = Some(UnlockKey::from_hex(v).map_err(|_| "a damaged key line".to_string())?)
            }
            _ => return Err("an unknown line".into()),
        }
    }
    match (uuid, boot, at) {
        (Some(uuid), Some(boot), Some(at)) => Ok(Some(Ticket {
            uuid,
            boot,
            at,
            key,
        })),
        _ => Err("a missing line".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    const DEV: &str = "/dev/sda4";
    const UUID: &str = "1b2c3d4e-0000-4000-8000-00000000abcd";
    const PW: &str = "correct horse battery";

    /// A LUKS2 header as cryptsetup would keep it: slot -> passphrase,
    /// and the KDF each slot got. Every call is recorded with its stdin.
    struct Luks {
        uuid: String,
        slots: BTreeMap<u8, Vec<u8>>,
        kdf: BTreeMap<u8, String>,
        opened: Vec<String>,
        calls: Vec<(Vec<String>, Vec<u8>)>,
        /// The next luksAddKey fails (a full disk, an I/O error).
        add_fails: bool,
    }

    impl Luks {
        fn new() -> Self {
            let mut slots = BTreeMap::new();
            slots.insert(0, PW.as_bytes().to_vec());
            Self {
                uuid: UUID.into(),
                slots,
                kdf: BTreeMap::new(),
                opened: Vec::new(),
                calls: Vec::new(),
                add_fails: false,
            }
        }
    }

    fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
        args.iter()
            .find_map(|a| a.strip_prefix(name)?.strip_prefix('='))
    }

    impl Run for Luks {
        fn run(&mut self, program: &str, args: &[String], stdin: Option<&[u8]>) -> Out {
            assert_eq!(program, "cryptsetup");
            let input = stdin.unwrap_or_default().to_vec();
            self.calls.push((args.to_vec(), input.clone()));
            let ok = |stdout: String| Out {
                ok: true,
                code: None,
                stdout,
                stderr: String::new(),
            };
            // Exit codes as cryptsetup's; the text is not English on
            // purpose: only the code may be read.
            let no = |code: i32, stderr: &str| Out {
                ok: false,
                code: Some(code),
                stdout: String::new(),
                stderr: format!("(translated) {stderr}"),
            };
            let size =
                |a: &[String]| flag(a, "--keyfile-size").map(|n| n.parse::<usize>().unwrap());
            match args[0].as_str() {
                "luksUUID" => ok(format!("{}\n", self.uuid)),
                "luksDump" => {
                    let mut s = String::from("LUKS header information\nKeyslots:\n");
                    for n in self.slots.keys() {
                        s.push_str(&format!("  {n}: luks2\n\tKey:        512 bits\n"));
                    }
                    s.push_str("Tokens:\nDigests:\n");
                    ok(s)
                }
                "luksAddKey" => {
                    assert!(args.contains(&"--batch-mode".to_string()));
                    if self.add_fails {
                        return no(1, "Not enough space in the header.");
                    }
                    let n = size(args).expect("existing key size");
                    let (old, rest) = input.split_at(n);
                    let new = rest
                        .strip_suffix(b"\n")
                        .expect("new key ends with a newline");
                    let proof = match flag(args, "--key-slot") {
                        Some(s) => self.slots.get(&s.parse().unwrap()) == Some(&old.to_vec()),
                        None => self.slots.values().any(|k| k == old),
                    };
                    if !proof {
                        return no(2, "No key available with this passphrase.");
                    }
                    let slot: u8 = flag(args, "--new-key-slot").unwrap().parse().unwrap();
                    if self.slots.contains_key(&slot) {
                        return no(1, "Key slot is in use.");
                    }
                    self.slots.insert(slot, new.to_vec());
                    let kdf = args
                        .iter()
                        .position(|a| a == "--pbkdf")
                        .map_or("argon2id".to_string(), |i| args[i + 1].clone());
                    self.kdf.insert(slot, kdf);
                    ok(String::new())
                }
                "open" => {
                    let slot: u8 = flag(args, "--key-slot").unwrap().parse().unwrap();
                    let n = size(args).unwrap_or(input.len());
                    let key = &input[..n.min(input.len())];
                    match self.slots.get(&slot) {
                        None => no(1, "No usable keyslot is available."),
                        Some(k) if k != key => no(2, "No key available with this passphrase."),
                        Some(_) => {
                            if !args.contains(&"--test-passphrase".to_string()) {
                                self.opened.push(args.last().unwrap().clone());
                            }
                            ok(String::new())
                        }
                    }
                }
                "luksKillSlot" => {
                    let slot: u8 = args.last().unwrap().parse().unwrap();
                    // With a key file, cryptsetup checks it against the
                    // other slots (also in batch mode).
                    if let Some(n) = size(args) {
                        let proof = &input[..n];
                        if !self.slots.iter().any(|(s, k)| *s != slot && k == proof) {
                            return no(2, "No key available with this passphrase.");
                        }
                    }
                    self.slots.remove(&slot);
                    ok(String::new())
                }
                other => panic!("unexpected cryptsetup {other}"),
            }
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("alp-restart-unlock-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("restart-unlock")
    }

    fn clock(boot: &str, secs: u64) -> Clock {
        Clock {
            boot: boot.into(),
            secs,
        }
    }

    fn key_text(k: &UnlockKey) -> Vec<u8> {
        hex(k).to_vec()
    }

    /// The machine with the restart slot made (the password was typed).
    fn ready() -> (Luks, UnlockKey) {
        let mut l = Luks::new();
        let auth = UnlockKey::generate().unwrap();
        assert!(!auth_ready(&mut l, DEV, &auth).unwrap());
        add_auth(&mut l, DEV, PW, &auth).unwrap();
        assert!(auth_ready(&mut l, DEV, &auth).unwrap());
        (l, auth)
    }

    /// No key or password ever reaches cryptsetup's arguments.
    fn no_secret_in_args(l: &Luks, secrets: &[Vec<u8>]) {
        for (args, _) in &l.calls {
            let line = args.join(" ");
            for s in secrets {
                assert!(!line.contains(std::str::from_utf8(s).unwrap()), "{line}");
            }
        }
    }

    #[test]
    fn restart_slot_is_made_with_the_password_on_stdin_and_a_cheap_kdf() {
        let (l, auth) = ready();
        assert_eq!(l.slots.keys().copied().collect::<Vec<_>>(), [0, AUTH_SLOT]);
        assert_eq!(l.slots[&AUTH_SLOT], key_text(&auth));
        assert_eq!(l.kdf[&AUTH_SLOT], "pbkdf2");
        let (args, input) = l.calls.iter().find(|(a, _)| a[0] == "luksAddKey").unwrap();
        assert!(args.contains(&format!("--keyfile-size={}", PW.len())));
        assert!(args.contains(&"--disable-external-tokens".to_string()));
        assert!(args.contains(&"--pbkdf-force-iterations".to_string()));
        assert!(input.starts_with(PW.as_bytes()));
        no_secret_in_args(&l, &[PW.as_bytes().to_vec(), key_text(&auth)]);
    }

    fn store_into(
        cell: &std::cell::RefCell<Option<Vec<u8>>>,
    ) -> impl FnMut(&UnlockKey) -> std::result::Result<(), String> + '_ {
        move |k| {
            *cell.borrow_mut() = Some(key_text(k));
            Ok(())
        }
    }

    #[test]
    fn ensure_auth_makes_keeps_and_repairs_slot_30() {
        let mut l = Luks::new();
        let kept = std::cell::RefCell::new(None);
        // First time: a key is stored, then slot 30 is made with it.
        assert!(ensure_auth(&mut l, DEV, PW, None, &mut store_into(&kept)).unwrap());
        let k1 = kept.borrow().clone().unwrap();
        assert_eq!(l.slots[&AUTH_SLOT], k1);
        // Again with the kept key: nothing changes.
        let stored = UnlockKey::from_hex(std::str::from_utf8(&k1).unwrap()).unwrap();
        let n = l.calls.len();
        assert!(!ensure_auth(&mut l, DEV, PW, Some(&stored), &mut store_into(&kept)).unwrap());
        assert!(
            l.calls[n..]
                .iter()
                .all(|(a, _)| a[0] != "luksAddKey" && a[0] != "luksKillSlot")
        );
        assert_eq!(kept.borrow().as_ref(), Some(&k1));
        // The kept key lost (or damaged): slot 30 is removed with the
        // password as proof BEFORE a new key is stored, then made again.
        // A store that fails after the removal: slot 30 is free, never
        // left holding a key other than the kept one.
        let mut refuse = |_: &UnlockKey| Err("disk full".to_string());
        assert!(ensure_auth(&mut l, DEV, PW, None, &mut refuse).is_err());
        assert!(!l.slots.contains_key(&AUTH_SLOT));
        assert_eq!(
            kept.borrow().as_ref(),
            Some(&k1),
            "the kept key is unchanged"
        );
        let mut store = store_into(&kept);
        assert!(ensure_auth(&mut l, DEV, PW, None, &mut store).unwrap());
        let kill = l
            .calls
            .iter()
            .rposition(|(a, _)| a[0] == "luksKillSlot")
            .expect("slot 30 removed");
        let add = l
            .calls
            .iter()
            .rposition(|(a, _)| a[0] == "luksAddKey")
            .unwrap();
        assert!(kill < add);
        assert_eq!(l.calls[kill].1, PW.as_bytes(), "the password is the proof");
        let k2 = kept.borrow().clone().unwrap();
        assert_ne!(k2, k1);
        assert_eq!(l.slots[&AUTH_SLOT], k2);
        // A wrong password removes nothing and stores nothing.
        let before = kept.borrow().clone();
        assert!(ensure_auth(&mut l, DEV, "wrong password", None, &mut store_into(&kept)).is_err());
        assert_eq!(l.slots[&AUTH_SLOT], k2);
        assert_eq!(*kept.borrow(), before);
    }

    #[test]
    fn remove_auth_needs_the_password() {
        let (mut l, _) = ready();
        assert!(remove_auth(&mut l, DEV, "wrong password").is_err());
        assert!(l.slots.contains_key(&AUTH_SLOT));
        remove_auth(&mut l, DEV, PW).unwrap();
        assert!(!l.slots.contains_key(&AUTH_SLOT) && l.slots.contains_key(&0));
        // Gone already: nothing to do.
        remove_auth(&mut l, DEV, PW).unwrap();
    }

    #[test]
    fn only_exit_code_2_means_a_wrong_key() {
        // Any other failure (out of memory, an I/O error) is an error,
        // never "not ready" (which would lead to making the slot again).
        struct Broken(Luks);
        impl Run for Broken {
            fn run(&mut self, p: &str, a: &[String], i: Option<&[u8]>) -> Out {
                if a[0] == "open" {
                    return Out {
                        ok: false,
                        code: Some(3),
                        stdout: String::new(),
                        stderr: "No key available with this passphrase.".into(),
                    };
                }
                self.0.run(p, a, i)
            }
        }
        let (l, auth) = ready();
        let mut b = Broken(l);
        assert!(auth_ready(&mut b, DEV, &auth).is_err());
        // An empty slot is "no" without asking cryptsetup.
        let mut l = Luks::new();
        let n = l.calls.len();
        assert!(!auth_ready(&mut l, DEV, &auth).unwrap());
        assert!(l.calls[n..].iter().all(|(a, _)| a[0] != "open"));
    }

    #[test]
    fn restart_slot_is_never_replaced() {
        let (mut l, _) = ready();
        let other = UnlockKey::generate().unwrap();
        let e = add_auth(&mut l, DEV, PW, &other).unwrap_err();
        assert!(e.detail.contains("in use"), "{}", e.detail);
        assert!(!auth_ready(&mut l, DEV, &other).unwrap());
        // A wrong password makes nothing.
        let mut fresh = Luks::new();
        assert!(add_auth(&mut fresh, DEV, "wrong password", &other).is_err());
        assert!(!fresh.slots.contains_key(&AUTH_SLOT));
    }

    #[test]
    fn armed_once_used_once_then_gone() {
        let (mut l, auth) = ready();
        let ticket = scratch("cycle");
        arm(&mut l, DEV, &ticket, &auth, &clock("boot-a", 1_000)).unwrap();
        // The ticket: 0600, this index, this boot, the key.
        let mode = std::os::unix::fs::PermissionsExt::mode(
            &std::fs::metadata(&ticket).unwrap().permissions(),
        );
        assert_eq!(mode & 0o777, 0o600);
        let t = read_ticket(&ticket).unwrap().unwrap();
        assert_eq!(
            (t.uuid.as_str(), t.boot.as_str(), t.at),
            (UUID, "boot-a", 1_000)
        );
        let once = key_text(t.key.as_ref().unwrap());
        assert_eq!(l.slots[&ONCE_SLOT], once);
        assert_eq!(l.kdf[&ONCE_SLOT], "pbkdf2");
        assert_ne!(once, key_text(&auth));
        // The password and recovery slots are untouched.
        assert_eq!(l.slots[&0], PW.as_bytes());

        // The next start, 90 s later.
        let o = take(&mut l, DEV, "alp-index", &ticket, &clock("boot-b", 1_090));
        assert_eq!(
            o,
            Outcome {
                taken: Taken::Opened,
                cleanup: None
            }
        );
        assert_eq!(l.opened, ["alp-index"]);
        let (args, _) = l
            .calls
            .iter()
            .rev()
            .find(|(a, _)| a[0] == "open" && !a.contains(&"--test-passphrase".to_string()))
            .unwrap();
        assert!(args.contains(&format!("--key-slot={ONCE_SLOT}")));
        assert!(!l.slots.contains_key(&ONCE_SLOT), "slot 31 removed");
        assert!(l.slots.contains_key(&AUTH_SLOT) && l.slots.contains_key(&0));
        assert!(!ticket.exists(), "ticket removed");
        no_secret_in_args(&l, &[once.clone(), key_text(&auth), PW.as_bytes().to_vec()]);

        // A second start finds nothing: one use only.
        let o = take(&mut l, DEV, "alp-index", &ticket, &clock("boot-c", 1_100));
        assert_eq!(o.taken, Taken::Nothing);
        assert_eq!(l.opened.len(), 1);
        // The next planned restart works again without the password.
        arm(&mut l, DEV, &ticket, &auth, &clock("boot-c", 2_000)).unwrap();
        let next = key_text(read_ticket(&ticket).unwrap().unwrap().key.as_ref().unwrap());
        assert_ne!(next, once, "a fresh key every time");
    }

    #[test]
    fn nothing_is_armed_without_the_restart_slot() {
        let mut l = Luks::new();
        let ticket = scratch("noauth");
        let auth = UnlockKey::generate().unwrap();
        let e = arm(&mut l, DEV, &ticket, &auth, &clock("b", 5)).unwrap_err();
        assert!(e.detail.contains("not made yet"), "{}", e.detail);
        assert!(!ticket.exists());
        assert!(!l.slots.contains_key(&ONCE_SLOT));
    }

    #[test]
    fn a_failed_slot_leaves_no_ticket() {
        let (mut l, auth) = ready();
        let ticket = scratch("addfails");
        l.add_fails = true;
        assert!(arm(&mut l, DEV, &ticket, &auth, &clock("b", 5)).is_err());
        assert!(!ticket.exists());
        assert!(!l.slots.contains_key(&ONCE_SLOT));
    }

    #[test]
    fn a_slot_31_without_a_ticket_is_not_ours() {
        let (mut l, auth) = ready();
        l.slots.insert(ONCE_SLOT, b"someone else".to_vec());
        let ticket = scratch("foreign");
        assert!(arm(&mut l, DEV, &ticket, &auth, &clock("b", 5)).is_err());
        assert_eq!(l.slots[&ONCE_SLOT], b"someone else");
        assert!(!ticket.exists());
        // A start with no ticket leaves it alone too.
        assert_eq!(
            take(&mut l, DEV, "m", &ticket, &clock("c", 9)).taken,
            Taken::Nothing
        );
        assert!(disarm(&mut l, DEV, &ticket).is_ok());
        assert_eq!(l.slots[&ONCE_SLOT], b"someone else");
    }

    #[test]
    fn too_late_or_clock_backwards_is_not_used_and_cleaned() {
        for (secs, why) in [
            (1_000 + MAX_AGE_SECS + 1, "out of time"),
            (1_000 - CLOCK_SLACK_SECS - 1, "out of time"),
        ] {
            let (mut l, auth) = ready();
            let ticket = scratch("late");
            arm(&mut l, DEV, &ticket, &auth, &clock("a", 1_000)).unwrap();
            let o = take(&mut l, DEV, "alp-index", &ticket, &clock("b", secs));
            assert!(
                matches!(&o.taken, Taken::NotUsed(m) if m.contains(why)),
                "{o:?}"
            );
            assert_eq!(o.cleanup, None);
            assert!(l.opened.is_empty());
            assert!(
                l.calls
                    .iter()
                    .all(|(a, _)| a[0] != "open" || a.contains(&"--test-passphrase".to_string())),
                "never tried"
            );
            assert!(!l.slots.contains_key(&ONCE_SLOT));
            assert!(!ticket.exists());
        }
        // Slack: a clock a little behind still counts.
        let (mut l, auth) = ready();
        let ticket = scratch("slack");
        arm(&mut l, DEV, &ticket, &auth, &clock("a", 1_000)).unwrap();
        let o = take(&mut l, DEV, "alp-index", &ticket, &clock("b", 1_000 - 60));
        assert_eq!(o.taken, Taken::Opened);
    }

    #[test]
    fn the_same_boot_waits_then_removes_it() {
        let (mut l, auth) = ready();
        let ticket = scratch("sameboot");
        arm(&mut l, DEV, &ticket, &auth, &clock("a", 1_000)).unwrap();
        // alpd started again before the restart: never used in this boot.
        assert_eq!(
            pending(&ticket, &clock("a", 1_100)),
            Some(MAX_AGE_SECS - 100)
        );
        assert_eq!(pending(&ticket, &clock("b", 1_100)), None);
        let o = take(&mut l, DEV, "alp-index", &ticket, &clock("a", 1_100));
        assert_eq!(
            o.taken,
            Taken::NotYet {
                left: MAX_AGE_SECS - 100
            }
        );
        assert!(l.slots.contains_key(&ONCE_SLOT) && ticket.exists());
        // The restart never happened: 10 minutes later it is gone.
        let o = take(
            &mut l,
            DEV,
            "alp-index",
            &ticket,
            &clock("a", 1_000 + MAX_AGE_SECS),
        );
        assert!(matches!(o.taken, Taken::NotUsed(_)), "{o:?}");
        assert!(!l.slots.contains_key(&ONCE_SLOT) && !ticket.exists());
        assert!(l.opened.is_empty());
    }

    #[test]
    fn no_boot_id_is_never_armed() {
        let (mut l, auth) = ready();
        let ticket = scratch("noboot");
        assert!(arm(&mut l, DEV, &ticket, &auth, &clock("", 1_000)).is_err());
        assert!(!l.slots.contains_key(&ONCE_SLOT) && !ticket.exists());
    }

    #[test]
    fn a_clock_moved_back_in_the_same_boot_ends_the_wait() {
        let (mut l, auth) = ready();
        let ticket = scratch("backwards");
        arm(&mut l, DEV, &ticket, &auth, &clock("a", 100_000)).unwrap();
        // Hours back: not a long wait with the key on disk, but gone now.
        let back = clock("a", 100_000 - 3 * 3600);
        assert_eq!(pending(&ticket, &back), None);
        let o = take(&mut l, DEV, "alp-index", &ticket, &back);
        assert!(matches!(o.taken, Taken::NotUsed(_)), "{o:?}");
        assert!(!l.slots.contains_key(&ONCE_SLOT) && !ticket.exists());
    }

    #[test]
    fn disarm_removes_the_slot_and_the_ticket() {
        let (mut l, auth) = ready();
        let ticket = scratch("disarm");
        arm(&mut l, DEV, &ticket, &auth, &clock("a", 1_000)).unwrap();
        disarm(&mut l, DEV, &ticket).unwrap();
        assert!(!l.slots.contains_key(&ONCE_SLOT) && !ticket.exists());
        assert!(l.slots.contains_key(&AUTH_SLOT) && l.slots.contains_key(&0));
        // Nothing left: a second disarm does nothing.
        let n = l.calls.len();
        disarm(&mut l, DEV, &ticket).unwrap();
        assert_eq!(l.calls.len(), n);
    }

    #[test]
    fn power_cut_after_the_ticket_before_the_slot() {
        // The ticket was written, the slot never made.
        let (mut l, _) = ready();
        let ticket = scratch("cut1");
        let t = Ticket {
            uuid: UUID.into(),
            boot: "a".into(),
            at: 1_000,
            key: Some(UnlockKey::generate().unwrap()),
        };
        write_ticket(&ticket, &t).unwrap();
        let o = take(&mut l, DEV, "alp-index", &ticket, &clock("b", 1_030));
        assert!(matches!(o.taken, Taken::NotUsed(_)), "{o:?}");
        assert_eq!(o.cleanup, None);
        assert!(l.opened.is_empty() && !ticket.exists());
        assert_eq!(l.slots.keys().copied().collect::<Vec<_>>(), [0, AUTH_SLOT]);
    }

    #[test]
    fn power_cut_while_it_was_being_used() {
        // The start rewrote the ticket without the key, then the power went:
        // slot 31 is still there. The next start never opens with it.
        let (mut l, auth) = ready();
        let ticket = scratch("cut2");
        arm(&mut l, DEV, &ticket, &auth, &clock("a", 1_000)).unwrap();
        let mut t = read_ticket(&ticket).unwrap().unwrap();
        t.key = None;
        write_ticket(&ticket, &t).unwrap();
        let text = std::fs::read_to_string(&ticket).unwrap();
        assert!(!text.contains("key="), "the key left the file");
        let o = take(&mut l, DEV, "alp-index", &ticket, &clock("b", 1_060));
        assert!(
            matches!(&o.taken, Taken::NotUsed(m) if m.contains("earlier start")),
            "{o:?}"
        );
        assert!(l.opened.is_empty());
        assert!(!l.slots.contains_key(&ONCE_SLOT) && !ticket.exists());
        assert!(auth_ready(&mut l, DEV, &auth).unwrap());
    }

    #[test]
    fn a_wrong_key_or_another_index_is_cleaned_without_opening() {
        // The key in the ticket does not open slot 31.
        let (mut l, auth) = ready();
        let ticket = scratch("wrongkey");
        arm(&mut l, DEV, &ticket, &auth, &clock("a", 1_000)).unwrap();
        l.slots.insert(ONCE_SLOT, b"changed".to_vec());
        let o = take(&mut l, DEV, "alp-index", &ticket, &clock("b", 1_050));
        assert!(matches!(o.taken, Taken::NotUsed(_)));
        assert!(l.opened.is_empty() && !l.slots.contains_key(&ONCE_SLOT) && !ticket.exists());

        // The ticket names another index (Start over made a new one):
        // the ticket goes, this index's slots are not touched.
        let (mut l, auth) = ready();
        let ticket = scratch("otherindex");
        arm(&mut l, DEV, &ticket, &auth, &clock("a", 1_000)).unwrap();
        l.uuid = "ffffffff-0000-4000-8000-000000000000".into();
        let o = take(&mut l, DEV, "alp-index", &ticket, &clock("b", 1_050));
        assert!(
            matches!(&o.taken, Taken::NotUsed(m) if m.contains("another index")),
            "{o:?}"
        );
        assert!(l.opened.is_empty() && !ticket.exists());
        assert!(l.slots.contains_key(&ONCE_SLOT), "not ours to remove");
    }

    #[test]
    fn the_last_slot_is_never_removed() {
        let mut l = Luks::new();
        l.slots.clear();
        l.slots.insert(ONCE_SLOT, b"x".to_vec());
        assert!(kill_once(&mut l, DEV).is_err());
        assert!(l.slots.contains_key(&ONCE_SLOT));
    }

    #[test]
    fn a_damaged_ticket_is_removed_with_slot_31() {
        let (mut l, auth) = ready();
        let ticket = scratch("damaged");
        arm(&mut l, DEV, &ticket, &auth, &clock("a", 1_000)).unwrap();
        std::fs::write(&ticket, "garbage\n").unwrap();
        let o = take(&mut l, DEV, "alp-index", &ticket, &clock("b", 1_010));
        assert!(matches!(o.taken, Taken::NotUsed(_)));
        assert!(!ticket.exists() && l.opened.is_empty());
        // Review 2026-12-22: slot 31 goes with it (a key left in old blocks
        // is worthless); the other slots stay.
        assert!(!l.slots.contains_key(&ONCE_SLOT));
        assert!(l.slots.contains_key(&AUTH_SLOT) && l.slots.contains_key(&0));
        // A lost ticket's orphan slot still goes at the next password.
        l.slots.insert(ONCE_SLOT, b"x".to_vec());
        clear_orphan(&mut l, DEV, &ticket).unwrap();
        assert!(!l.slots.contains_key(&ONCE_SLOT));
        arm(&mut l, DEV, &ticket, &auth, &clock("b", 2_100)).unwrap();
        // With a ticket present, it leaves slot 31 alone.
        clear_orphan(&mut l, DEV, &ticket).unwrap();
        assert!(l.slots.contains_key(&ONCE_SLOT));
    }
}
