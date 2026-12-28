// SPDX-License-Identifier: AGPL-3.0-or-later
//! Change the ALP-OS Password on the index without the old one (ADR 0054,
//! owner option A). Only cryptsetup does cryptography here; this module
//! decides which key slot is added, tested and removed, and in which order.
//!
//! - Slot [`CHANGE_SLOT`] (permanent): a random key kept inside the index
//!   (the caller stores it), made after a typed password opened the index,
//!   like the restart slot 30 of ADR 0053. It (or slot 30's key) is the
//!   proof for adding the new password's slot, so the old password is not
//!   needed (the person may have forgotten it).
//! - Password slots: 0 to [`LAST_PASSWORD_SLOT`]. The new password goes into
//!   the lowest free one, is tested, and only then is every other password
//!   slot removed. Slots 29, 30 and 31 are never touched by a change.
//!
//! The order keeps the index openable at every step: before the new slot is
//! made only the old password opens it, after that both, after the removal
//! only the new one. A marker (kept by the caller inside the index) names
//! the new slot while a change runs; [`settle`] finishes or undoes a change
//! a power cut left, deciding by the password that was typed.
//!
//! Every secret reaches cryptsetup on stdin (never argv, the environment or
//! a log), in wiped buffers allocated once at their full size.

use alp_crypto::keys::{UNLOCK_KEY_HEX, UnlockKey};
use alp_hw::{HwError, Result};
use zeroize::Zeroizing;

use crate::pool::{Out, Run, keyslots};
use crate::restart_unlock::{
    AUTH_SLOT, CHEAP_KDF, NO_TOKENS, WRONG_KEY, opens, push_hex, secret_buf,
};

/// The change slot of the index (ADR 0054).
pub const CHANGE_SLOT: u8 = 29;
/// The highest slot a password may use (29 to 31 are ALP-OS's own keys).
pub const LAST_PASSWORD_SLOT: u8 = 28;
/// Argon2id memory of the password slot, KiB (the index's cost, ADR 0012).
pub const PASSWORD_PBKDF_MEMORY_KIB: &str = "262144";

const CODE: &str = "ALP-KEY-200";

fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

/// cryptsetup's stderr is kept (it never echoes a secret); never stdin.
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

/// What proves to cryptsetup that the caller may change the key slots.
pub enum Proof<'a> {
    /// A random key kept in the index that opens `slot` (29 or 30).
    Key { slot: u8, key: &'a UnlockKey },
    /// A typed password (the current one, or the new one once its slot
    /// exists).
    Password(&'a str),
}

impl std::fmt::Debug for Proof<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Proof::Key { slot, .. } => write!(f, "Proof::Key(slot {slot}, <redacted>)"),
            Proof::Password(_) => f.write_str("Proof::Password(<redacted>)"),
        }
    }
}

impl Proof<'_> {
    fn len(&self) -> usize {
        match self {
            Proof::Key { .. } => UNLOCK_KEY_HEX,
            Proof::Password(p) => p.len(),
        }
    }

    /// The proof's bytes in a wiped buffer with room for `extra` more.
    fn buffer(&self, extra: usize) -> Zeroizing<Vec<u8>> {
        let mut buf = secret_buf(self.len() + extra);
        match self {
            Proof::Key { key, .. } => push_hex(&mut buf, key),
            Proof::Password(p) => buf.extend_from_slice(p.as_bytes()),
        }
        buf
    }

    /// `--key-slot` for a key: cryptsetup checks only that slot.
    fn slot_arg(&self) -> Option<String> {
        match self {
            Proof::Key { slot, .. } => Some(format!("--key-slot={slot}")),
            Proof::Password(_) => None,
        }
    }

    fn check(&self) -> Result<()> {
        match self {
            Proof::Key { slot, .. } if ![CHANGE_SLOT, AUTH_SLOT].contains(slot) => Err(error(
                format!("key slot {slot} is not a key slot of ALP-OS"),
            )),
            Proof::Password(p) => one_line(p),
            Proof::Key { .. } => Ok(()),
        }
    }
}

/// A password reaches cryptsetup as one line: never empty, never a newline
/// (cryptsetup would cut it there).
fn one_line(pw: &str) -> Result<()> {
    if pw.is_empty() || pw.contains('\n') || pw.contains('\r') {
        return Err(error("the password must be one non-empty line"));
    }
    Ok(())
}

/// Does `proof` open its slot (a key) or any slot (a password) of `dev`?
/// Nothing is opened.
pub fn proof_works(r: &mut dyn Run, dev: &str, proof: &Proof) -> Result<bool> {
    if matches!(proof, Proof::Key { .. }) {
        proof.check()?;
    }
    match proof {
        Proof::Key { slot, key } => opens(r, dev, *slot, key),
        Proof::Password(pw) => password_opens(r, dev, pw, None),
    }
}

/// Does `pw` open `slot` (or, with None, any slot) of `dev`? An empty slot
/// is "no" without asking cryptsetup.
pub fn password_opens(r: &mut dyn Run, dev: &str, pw: &str, slot: Option<u8>) -> Result<bool> {
    if one_line(pw).is_err() {
        return Ok(false);
    }
    if let Some(s) = slot
        && !keyslots(r, dev)?.contains(&s)
    {
        return Ok(false);
    }
    let mut args = owned(&["open", "--test-passphrase", NO_TOKENS]);
    if let Some(s) = slot {
        args.push(format!("--key-slot={s}"));
    }
    args.push("--key-file=-".into());
    args.push(dev.into());
    let input = Proof::Password(pw).buffer(0);
    let out = r.run("cryptsetup", &args, Some(&input));
    if out.ok {
        Ok(true)
    } else if out.code == Some(WRONG_KEY) {
        Ok(false)
    } else {
        Err(fail(&format!("test {dev}"), &out))
    }
}

/// The lowest free password slot (0 to 28).
pub fn free_password_slot(used: &[u8]) -> Option<u8> {
    (0..=LAST_PASSWORD_SLOT).find(|s| !used.contains(s))
}

/// The password slots of `used` other than `keep` (what a finished change
/// removes).
pub fn other_password_slots(used: &[u8], keep: u8) -> Vec<u8> {
    used.iter()
        .copied()
        .filter(|s| *s <= LAST_PASSWORD_SLOT && *s != keep)
        .collect()
}

/// Make `slot` with the random `key`, proven by `proof` (both on stdin:
/// the proof first, `--keyfile-size` bytes, then the key's 64 hex bytes as
/// one line). Only into a free slot. PBKDF2 with cryptsetup's minimum: the
/// key is random (ADR 0053).
fn add_key(r: &mut dyn Run, dev: &str, proof: &Proof, key: &UnlockKey, slot: u8) -> Result<()> {
    proof.check()?;
    if keyslots(r, dev)?.contains(&slot) {
        return Err(error(format!("key slot {slot} of {dev} is in use already")));
    }
    let mut input = proof.buffer(UNLOCK_KEY_HEX + 1);
    push_hex(&mut input, key);
    input.push(b'\n');
    let mut args = owned(&[
        "luksAddKey",
        "--batch-mode",
        "--force-password",
        NO_TOKENS,
        "--key-file=-",
        &format!("--keyfile-size={}", proof.len()),
    ]);
    args.extend(proof.slot_arg());
    args.push(format!("--new-key-slot={slot}"));
    args.extend(owned(&CHEAP_KDF));
    args.push(dev.to_string());
    let out = r.run("cryptsetup", &args, Some(&input));
    if !out.ok {
        return Err(fail(&format!("luksAddKey {dev} slot {slot}"), &out));
    }
    Ok(())
}

/// Remove `slot` of `dev`, proven by `proof`: cryptsetup (2.7.5
/// `verify_keyslot`, also in batch mode with a key file) requires the proof
/// to open another slot, so the last way in is never removed. Not there:
/// nothing to do.
fn kill(r: &mut dyn Run, dev: &str, proof: &Proof, slot: u8) -> Result<()> {
    proof.check()?;
    if !keyslots(r, dev)?.contains(&slot) {
        return Ok(());
    }
    let input = proof.buffer(0);
    let out = r.run(
        "cryptsetup",
        &owned(&[
            "luksKillSlot",
            "--batch-mode",
            NO_TOKENS,
            "--key-file=-",
            &format!("--keyfile-size={}", proof.len()),
            dev,
            &slot.to_string(),
        ]),
        Some(&input),
    );
    if !out.ok {
        return Err(fail(&format!("luksKillSlot {dev} {slot}"), &out));
    }
    Ok(())
}

/// After a typed `password` opened the index: make sure the change slot
/// opens with the key kept in the index (`stored`); `store` keeps a new key
/// inside the index (atomically). The same order as the restart slot
/// (`restart_unlock::ensure_auth`): a slot 29 holding another key is
/// removed first (password as proof), then a new key is stored, then the
/// slot is made. `Ok(true)`: made now.
pub fn ensure_change_key(
    r: &mut dyn Run,
    dev: &str,
    password: &str,
    stored: Option<&UnlockKey>,
    store: &mut dyn FnMut(&UnlockKey) -> std::result::Result<(), String>,
) -> Result<bool> {
    one_line(password)?;
    let proof = Proof::Password(password);
    if keyslots(r, dev)?.contains(&CHANGE_SLOT) {
        if let Some(k) = stored
            && opens(r, dev, CHANGE_SLOT, k)?
        {
            return Ok(false);
        }
        kill(r, dev, &proof, CHANGE_SLOT)?;
    }
    let key = UnlockKey::generate().map_err(|e| error(e.to_string()))?;
    store(&key).map_err(|e| error(format!("the change key: {e}")))?;
    add_key(r, dev, &proof, &key, CHANGE_SLOT)?;
    Ok(true)
}

/// Replace the index password with `new_password`, proven by `proof` (the
/// change key, the restart key, or the current password). `marker` keeps
/// the new slot's number inside the index while the change runs
/// (`Some(n)`: write it, synced; `None`: remove it). Order (ADR 0054):
/// marker, new slot (argon2id), test it, remove every other password slot
/// with the new password as proof, remove the marker. If the new slot does
/// not open, it is removed again and the old password still works.
/// `left`: the slot a marker of an interrupted change still names; then
/// nothing is done ([`settle`] it first, with a typed password).
/// Returns the new slot.
pub fn change(
    r: &mut dyn Run,
    dev: &str,
    proof: &Proof,
    new_password: &str,
    left: Option<u8>,
    marker: &mut dyn FnMut(Option<u8>) -> std::result::Result<(), String>,
) -> Result<u8> {
    if let Some(n) = left {
        return Err(error(format!(
            "an interrupted change (slot {n}) must be settled by a sign-in first"
        )));
    }
    proof.check()?;
    one_line(new_password)?;
    if !proof_works(r, dev, proof)? {
        return Err(error("the proof does not open the index"));
    }
    let used = keyslots(r, dev)?;
    let n = free_password_slot(&used).ok_or_else(|| error("no free key slot for the password"))?;
    marker(Some(n)).map_err(|e| error(format!("the change marker: {e}")))?;
    // The proof, then the new password as one line.
    let mut input = proof.buffer(new_password.len() + 1);
    input.extend_from_slice(new_password.as_bytes());
    input.push(b'\n');
    let mut args = owned(&[
        "luksAddKey",
        "--batch-mode",
        "--force-password",
        NO_TOKENS,
        "--key-file=-",
        &format!("--keyfile-size={}", proof.len()),
    ]);
    args.extend(proof.slot_arg());
    args.extend(owned(&[
        &format!("--new-key-slot={n}"),
        "--pbkdf",
        "argon2id",
        "--pbkdf-memory",
        PASSWORD_PBKDF_MEMORY_KIB,
        dev,
    ]));
    let out = r.run("cryptsetup", &args, Some(&input));
    drop(input);
    if !out.ok {
        let e = fail(&format!("luksAddKey {dev} slot {n}"), &out);
        // cryptsetup may have written the slot before it failed: look. A
        // slot n that is there goes again with the original proof; only
        // when the header says it is gone does the marker go too (else the
        // next sign-in settles it).
        let gone = match keyslots(r, dev) {
            Ok(used) if !used.contains(&n) => true,
            Ok(_) => kill(r, dev, proof, n).is_ok(),
            Err(_) => false,
        };
        // What stays is said: the next change waits for a sign-in then.
        let stays = if gone {
            marker(None).err()
        } else {
            Some(format!("slot {n} may be there"))
        };
        return Err(match stays {
            None => e,
            Some(s) => error(format!("{}; left for the next sign-in: {s}", e.detail)),
        });
    }
    let tested = password_opens(r, dev, new_password, Some(n));
    if !matches!(tested, Ok(true)) {
        // Undo with the original proof (it opens another slot); the old
        // password keeps working.
        let undone = kill(r, dev, proof, n)
            .and_then(|()| marker(None).map_err(|e| error(format!("the change marker: {e}"))));
        let why = match tested {
            Err(e) => e.detail,
            _ => "the new password does not open its slot".into(),
        };
        return Err(error(match undone {
            Ok(()) => format!("{why}; the new slot was removed again"),
            Err(u) => format!("{why}; left for the next sign-in: {}", u.detail),
        }));
    }
    let new_proof = Proof::Password(new_password);
    for k in other_password_slots(&keyslots(r, dev)?, n) {
        kill(r, dev, &new_proof, k)?;
    }
    // The new password is the only one now. A marker that stays is no reason
    // to call that a failure: the person would go back to the old password.
    // The next sign-in takes it away ([`settle`]).
    if let Err(e) = marker(None) {
        eprintln!("ALP-OS: the password is changed; the change marker stays: {e}");
    }
    Ok(n)
}

/// What [`settle`] did with a change a power cut left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settled {
    /// The typed password is the new one: the other password slots went.
    Finished,
    /// The typed password is an older one: the new slot went.
    Undone,
    /// The new slot was never made: only the marker goes.
    NotStarted,
}

/// A marker named slot `n` (a change was cut off). `typed` is the password
/// that was just typed and opened the index: it wins. It opens `n`: the
/// other password slots are removed. It opens another slot: `n` is
/// removed. Either way the slot `typed` opens stays. The caller removes the
/// marker afterwards.
pub fn settle(r: &mut dyn Run, dev: &str, n: u8, typed: &str) -> Result<Settled> {
    one_line(typed)?;
    if n > LAST_PASSWORD_SLOT {
        return Err(error(format!("key slot {n} is not a password slot")));
    }
    let used = keyslots(r, dev)?;
    if !used.contains(&n) {
        return Ok(Settled::NotStarted);
    }
    let proof = Proof::Password(typed);
    if password_opens(r, dev, typed, Some(n))? {
        for k in other_password_slots(&used, n) {
            kill(r, dev, &proof, k)?;
        }
        Ok(Settled::Finished)
    } else {
        // The typed password must open another slot, or cryptsetup refuses
        // the removal (never the last way in).
        kill(r, dev, &proof, n)?;
        Ok(Settled::Undone)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::restart_unlock::hex;
    use std::collections::BTreeMap;

    const DEV: &str = "/dev/sda4";
    const OLD: &str = "the old password";
    const NEW: &str = "a brand new password";

    /// A LUKS2 header: slot -> secret, the KDF each slot got, every call
    /// with its stdin. `fail_on`: the n-th call (from 1) of this action fails.
    struct Luks {
        slots: BTreeMap<u8, Vec<u8>>,
        kdf: BTreeMap<u8, String>,
        calls: Vec<(Vec<String>, Vec<u8>)>,
        fail_on: Option<(&'static str, usize)>,
        /// luksAddKey "succeeds" but stores another secret (a slot that
        /// does not open with the new password).
        add_corrupts: bool,
        /// luksAddKey writes the slot, then fails (a cut write reported).
        add_writes_then_fails: bool,
    }

    impl Luks {
        fn new() -> Self {
            let mut slots = BTreeMap::new();
            slots.insert(0, OLD.as_bytes().to_vec());
            Self {
                slots,
                kdf: BTreeMap::new(),
                calls: Vec::new(),
                fail_on: None,
                add_corrupts: false,
                add_writes_then_fails: false,
            }
        }

        fn with_key(mut self, slot: u8, key: &UnlockKey) -> Self {
            self.slots.insert(slot, hex(key).to_vec());
            self
        }

        fn opens(&self, secret: &str) -> Vec<u8> {
            self.slots
                .iter()
                .filter(|(_, k)| k.as_slice() == secret.as_bytes())
                .map(|(s, _)| *s)
                .collect()
        }

        fn actions(&self) -> Vec<String> {
            self.calls
                .iter()
                .filter(|(a, _)| a[0] != "luksDump")
                .map(|(a, _)| {
                    let slot = flag(a, "--new-key-slot")
                        .or_else(|| flag(a, "--key-slot"))
                        .map(str::to_string);
                    match a[0].as_str() {
                        "luksKillSlot" => format!("kill {}", a.last().unwrap()),
                        "luksAddKey" => format!("add {}", flag(a, "--new-key-slot").unwrap()),
                        "open" => format!("test {}", slot.unwrap_or_else(|| "any".into())),
                        o => o.to_string(),
                    }
                })
                .collect()
        }
    }

    fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
        args.iter()
            .find_map(|a| a.strip_prefix(name)?.strip_prefix('='))
    }

    impl Run for Luks {
        fn run(&mut self, program: &str, args: &[String], stdin: Option<&[u8]>) -> Out {
            assert_eq!(program, "cryptsetup");
            // No secret on the command line, ever.
            for a in args {
                for s in [OLD, NEW] {
                    assert!(!a.contains(s), "secret in argv: {a}");
                }
            }
            let input = stdin.unwrap_or_default().to_vec();
            self.calls.push((args.to_vec(), input.clone()));
            let ok = || Out {
                ok: true,
                code: None,
                stdout: String::new(),
                stderr: String::new(),
            };
            let no = |code: i32, stderr: &str| Out {
                ok: false,
                code: Some(code),
                stdout: String::new(),
                stderr: format!("(translated) {stderr}"),
            };
            let action = args[0].as_str();
            if let Some((a, n)) = self.fail_on
                && a == action
            {
                let seen = self.calls.iter().filter(|(c, _)| c[0] == a).count();
                if seen == n {
                    return no(1, "I/O error");
                }
            }
            let size =
                |a: &[String]| flag(a, "--keyfile-size").map(|n| n.parse::<usize>().unwrap());
            match action {
                "luksDump" => {
                    let mut s = String::from("LUKS header information\nKeyslots:\n");
                    for n in self.slots.keys() {
                        s.push_str(&format!("  {n}: luks2\n\tKey:        512 bits\n"));
                    }
                    s.push_str("Tokens:\nDigests:\n");
                    Out { stdout: s, ..ok() }
                }
                "luksAddKey" => {
                    assert!(args.contains(&"--batch-mode".to_string()));
                    assert!(args.contains(&NO_TOKENS.to_string()));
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
                    let mut stored = new.to_vec();
                    if self.add_corrupts {
                        stored.push(b'!');
                    }
                    self.slots.insert(slot, stored);
                    if self.add_writes_then_fails {
                        return no(1, "Failed to write the header.");
                    }
                    let kdf = args
                        .iter()
                        .position(|a| a == "--pbkdf")
                        .map_or("default".to_string(), |i| args[i + 1].clone());
                    self.kdf.insert(slot, kdf);
                    ok()
                }
                "open" => {
                    assert!(args.contains(&"--test-passphrase".to_string()));
                    let n = size(args).unwrap_or(input.len());
                    let key = &input[..n.min(input.len())];
                    let hit = match flag(args, "--key-slot") {
                        Some(s) => match self.slots.get(&s.parse().unwrap()) {
                            None => return no(1, "No usable keyslot is available."),
                            Some(k) => k == key,
                        },
                        None => self.slots.values().any(|k| k == key),
                    };
                    if hit {
                        ok()
                    } else {
                        no(2, "No key available with this passphrase.")
                    }
                }
                "luksKillSlot" => {
                    let slot: u8 = args.last().unwrap().parse().unwrap();
                    let n = size(args).expect("a proof goes with every removal");
                    let proof = &input[..n];
                    if !self.slots.iter().any(|(s, k)| *s != slot && k == proof) {
                        return no(2, "No key available with this passphrase.");
                    }
                    self.slots.remove(&slot);
                    ok()
                }
                other => panic!("unexpected cryptsetup {other}"),
            }
        }
    }

    fn any_marker() -> impl FnMut(Option<u8>) -> std::result::Result<(), String> {
        |_| Ok(())
    }

    fn no_secret(e: &HwError) {
        for s in [OLD, NEW] {
            assert!(!e.detail.contains(s), "secret in the error: {}", e.detail);
        }
    }

    #[test]
    fn the_new_slot_is_added_and_tested_before_the_old_one_goes() {
        let key = UnlockKey::generate().unwrap();
        let mut l = Luks::new().with_key(CHANGE_SLOT, &key);
        let mut seen = Vec::new();
        let n = change(
            &mut l,
            DEV,
            &Proof::Key {
                slot: CHANGE_SLOT,
                key: &key,
            },
            NEW,
            None,
            &mut |m| {
                seen.push(m);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(n, 1);
        assert_eq!(seen, [Some(1), None]);
        assert_eq!(l.actions(), ["test 29", "add 1", "test 1", "kill 0"]);
        assert_eq!(l.opens(NEW), [1]);
        assert!(l.opens(OLD).is_empty());
        assert!(l.slots.contains_key(&CHANGE_SLOT));
        assert_eq!(l.kdf[&1], "argon2id");
        // The add proved itself with the change key, on slot 29 only, and
        // the removal with the new password.
        let add = &l.calls.iter().find(|(a, _)| a[0] == "luksAddKey").unwrap();
        assert_eq!(flag(&add.0, "--key-slot"), Some("29"));
        assert!(add.0.contains(&"262144".to_string()));
        let killed = &l
            .calls
            .iter()
            .find(|(a, _)| a[0] == "luksKillSlot")
            .unwrap();
        assert_eq!(killed.1, NEW.as_bytes());
    }

    #[test]
    fn the_restart_key_or_the_current_password_can_be_the_proof() {
        let key = UnlockKey::generate().unwrap();
        let mut l = Luks::new().with_key(30, &key);
        change(
            &mut l,
            DEV,
            &Proof::Key {
                slot: 30,
                key: &key,
            },
            NEW,
            None,
            &mut any_marker(),
        )
        .unwrap();
        assert_eq!(l.opens(NEW), [1]);
        assert!(l.opens(OLD).is_empty());
        assert!(l.slots.contains_key(&30));

        let mut l = Luks::new();
        change(
            &mut l,
            DEV,
            &Proof::Password(OLD),
            NEW,
            None,
            &mut any_marker(),
        )
        .unwrap();
        assert_eq!(l.opens(NEW), [1]);
        assert!(l.opens(OLD).is_empty());
    }

    #[test]
    fn a_wrong_proof_changes_nothing() {
        let key = UnlockKey::generate().unwrap();
        let other = UnlockKey::generate().unwrap();
        let mut l = Luks::new().with_key(CHANGE_SLOT, &key);
        let e = change(
            &mut l,
            DEV,
            &Proof::Key {
                slot: CHANGE_SLOT,
                key: &other,
            },
            NEW,
            None,
            &mut |_| panic!("no marker for a refused change"),
        )
        .unwrap_err();
        assert_eq!(e.code, "ALP-KEY-200");
        assert_eq!(l.opens(OLD), [0]);
        let e = change(
            &mut l,
            DEV,
            &Proof::Password("not it"),
            NEW,
            None,
            &mut any_marker(),
        )
        .unwrap_err();
        no_secret(&e);
        assert_eq!(l.opens(OLD), [0]);
        assert!(l.opens(NEW).is_empty());
    }

    #[test]
    fn a_proof_slot_below_29_is_refused() {
        let key = UnlockKey::generate().unwrap();
        let mut l = Luks::new();
        assert!(
            change(
                &mut l,
                DEV,
                &Proof::Key { slot: 0, key: &key },
                NEW,
                None,
                &mut any_marker()
            )
            .is_err()
        );
        assert!(l.calls.is_empty());
    }

    #[test]
    fn a_failed_add_leaves_the_old_password() {
        let key = UnlockKey::generate().unwrap();
        let mut l = Luks::new().with_key(CHANGE_SLOT, &key);
        l.fail_on = Some(("luksAddKey", 1));
        let mut seen = Vec::new();
        let e = change(
            &mut l,
            DEV,
            &Proof::Key {
                slot: CHANGE_SLOT,
                key: &key,
            },
            NEW,
            None,
            &mut |m| {
                seen.push(m);
                Ok(())
            },
        )
        .unwrap_err();
        no_secret(&e);
        assert_eq!(seen, [Some(1), None]);
        assert_eq!(l.opens(OLD), [0]);
        assert!(l.opens(NEW).is_empty());
    }

    #[test]
    fn a_new_slot_that_does_not_open_is_removed_and_the_old_password_stays() {
        let key = UnlockKey::generate().unwrap();
        let mut l = Luks::new().with_key(CHANGE_SLOT, &key);
        l.add_corrupts = true;
        let e = change(
            &mut l,
            DEV,
            &Proof::Key {
                slot: CHANGE_SLOT,
                key: &key,
            },
            NEW,
            None,
            &mut any_marker(),
        )
        .unwrap_err();
        no_secret(&e);
        assert!(e.detail.contains("removed again"), "{}", e.detail);
        assert_eq!(l.actions(), ["test 29", "add 1", "test 1", "kill 1"]);
        assert_eq!(l.opens(OLD), [0]);
        assert!(!l.slots.contains_key(&1));
    }

    #[test]
    fn a_failed_removal_leaves_both_passwords_and_the_marker() {
        let key = UnlockKey::generate().unwrap();
        let mut l = Luks::new().with_key(CHANGE_SLOT, &key);
        l.fail_on = Some(("luksKillSlot", 1));
        let mut seen = Vec::new();
        let e = change(
            &mut l,
            DEV,
            &Proof::Key {
                slot: CHANGE_SLOT,
                key: &key,
            },
            NEW,
            None,
            &mut |m| {
                seen.push(m);
                Ok(())
            },
        )
        .unwrap_err();
        no_secret(&e);
        // Never neither: both open, and the marker stays for the next sign-in.
        assert_eq!(seen, [Some(1)]);
        assert_eq!(l.opens(OLD), [0]);
        assert_eq!(l.opens(NEW), [1]);
    }

    #[test]
    fn every_older_password_slot_goes_but_never_29_to_31() {
        let key = UnlockKey::generate().unwrap();
        let restart = UnlockKey::generate().unwrap();
        let once = UnlockKey::generate().unwrap();
        let mut l = Luks::new()
            .with_key(CHANGE_SLOT, &key)
            .with_key(30, &restart)
            .with_key(31, &once);
        // An earlier cut change and an old TPM slot.
        l.slots.insert(1, b"an even older one".to_vec());
        l.slots.insert(2, b"tpm".to_vec());
        let n = change(
            &mut l,
            DEV,
            &Proof::Key {
                slot: CHANGE_SLOT,
                key: &key,
            },
            NEW,
            None,
            &mut any_marker(),
        )
        .unwrap();
        assert_eq!(n, 3);
        assert_eq!(l.slots.keys().copied().collect::<Vec<_>>(), [3, 29, 30, 31]);
    }

    #[test]
    fn a_cut_change_is_finished_by_the_new_password_and_undone_by_the_old() {
        let mk = || {
            let mut l = Luks::new();
            l.slots.insert(1, NEW.as_bytes().to_vec());
            l
        };
        let mut l = mk();
        assert_eq!(settle(&mut l, DEV, 1, NEW).unwrap(), Settled::Finished);
        assert_eq!(l.slots.keys().copied().collect::<Vec<_>>(), [1]);
        let mut l = mk();
        assert_eq!(settle(&mut l, DEV, 1, OLD).unwrap(), Settled::Undone);
        assert_eq!(l.slots.keys().copied().collect::<Vec<_>>(), [0]);
        // Cut before the slot was made.
        let mut l = Luks::new();
        assert_eq!(settle(&mut l, DEV, 1, OLD).unwrap(), Settled::NotStarted);
        assert_eq!(l.opens(OLD), [0]);
        assert!(settle(&mut l, DEV, 29, OLD).is_err());
    }

    #[test]
    fn the_change_key_is_made_once_and_replaced_when_it_does_not_match() {
        let mut l = Luks::new();
        let mut kept: Option<UnlockKey> = None;
        let made = ensure_change_key(&mut l, DEV, OLD, None, &mut |k| {
            kept = Some(UnlockKey::from_hex(std::str::from_utf8(&hex(k)).unwrap()).unwrap());
            Ok(())
        })
        .unwrap();
        assert!(made);
        let k = kept.take().unwrap();
        assert_eq!(l.kdf[&CHANGE_SLOT], "pbkdf2");
        assert!(!ensure_change_key(&mut l, DEV, OLD, Some(&k), &mut |_| panic!("kept")).unwrap());
        // A lost key: slot 29 is made again with a new one.
        let lost = UnlockKey::generate().unwrap();
        assert!(ensure_change_key(&mut l, DEV, OLD, Some(&lost), &mut |_| Ok(())).unwrap());
        assert!(l.actions().contains(&"kill 29".to_string()));
    }

    #[test]
    fn passwords_with_a_newline_are_refused() {
        let mut l = Luks::new();
        assert!(
            change(
                &mut l,
                DEV,
                &Proof::Password(OLD),
                "two\nlines",
                None,
                &mut any_marker()
            )
            .is_err()
        );
        assert!(!password_opens(&mut l, DEV, "x\ny", None).unwrap());
        assert_eq!(
            format!("{:?}", Proof::Password(OLD)),
            "Proof::Password(<redacted>)"
        );
    }

    #[test]
    fn a_left_marker_is_settled_first() {
        let key = UnlockKey::generate().unwrap();
        let mut l = Luks::new().with_key(CHANGE_SLOT, &key);
        let proof = Proof::Key {
            slot: CHANGE_SLOT,
            key: &key,
        };
        let e = change(&mut l, DEV, &proof, NEW, Some(1), &mut |_| {
            panic!("the marker stays as it is")
        })
        .unwrap_err();
        assert!(e.detail.contains("settled"), "{}", e.detail);
        assert!(l.calls.is_empty());
    }

    #[test]
    fn an_add_that_wrote_the_slot_and_failed_is_removed_again() {
        let key = UnlockKey::generate().unwrap();
        let mut l = Luks::new().with_key(CHANGE_SLOT, &key);
        l.add_writes_then_fails = true;
        let mut seen = Vec::new();
        let proof = Proof::Key {
            slot: CHANGE_SLOT,
            key: &key,
        };
        let e = change(&mut l, DEV, &proof, NEW, None, &mut |m| {
            seen.push(m);
            Ok(())
        })
        .unwrap_err();
        no_secret(&e);
        assert_eq!(seen, [Some(1), None]);
        assert!(!l.slots.contains_key(&1));
        assert_eq!(l.opens(OLD), [0]);
        // The removal itself fails: the marker stays for the next sign-in.
        let mut l = Luks::new().with_key(CHANGE_SLOT, &key);
        l.add_writes_then_fails = true;
        l.fail_on = Some(("luksKillSlot", 1));
        let mut seen = Vec::new();
        assert!(
            change(&mut l, DEV, &proof, NEW, None, &mut |m| {
                seen.push(m);
                Ok(())
            })
            .is_err()
        );
        assert_eq!(seen, [Some(1)]);
        assert_eq!(l.opens(OLD), [0]);
    }

    #[test]
    fn free_and_other_slots() {
        assert_eq!(free_password_slot(&[0, 1, 29, 30]), Some(2));
        assert_eq!(free_password_slot(&(0..=28).collect::<Vec<_>>()), None);
        assert_eq!(other_password_slots(&[0, 2, 3, 29, 30, 31], 2), [0, 3]);
    }
}
