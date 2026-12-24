// SPDX-License-Identifier: AGPL-3.0-or-later
//! The settings kept on the archive itself (ADR 0041), so that an archive
//! opened on another system disk brings them back. Only for an archive on
//! its own disks (`pool`).
//!
//! Where: [`DIR`] at the pool's top level, which only root reaches and Files
//! never shows.
//! - Encrypted archive: [`IN_POOL`], a file inside the archive's own LUKS2
//!   encryption. The password, the words and the index's key open the
//!   archive and so also this file; no key slot is added for it.
//! - Archive without encryption: [`BOX`], a LUKS2 container made by
//!   cryptsetup (`alp_storage::backup_box`) with a slot for the ALP-OS
//!   Password. Without an ALP-OS Password there is no backup: nothing is
//!   ever written readable.
//!
//! Beside the settings it holds what paired phones need to go on
//! ([`crate::phonekeys`]). That part stands on its own: damaged, it is left
//! out, and the settings still come back.
//!
//! Never in it: the ALP-OS Password, a phone's password, the words, a key
//! of the archive, a Wi-Fi password, anything about the Secret folder or
//! faces.
//!
//! Whose backup is on the archive: an index that made it or took it back
//! holds [`TAKEN_REL`]. Without that note the backup is from an earlier
//! system and is never written over; its settings are taken back first, or
//! the person says to go on without them.

use std::fs;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use alp_crypto::keys::UnlockKey;
use alp_storage::backup_box::{BackupBox, By};
use alp_storage::pool::{Run, System};
use serde_json::Value;
use zeroize::Zeroizing;

use crate::work::{self, Kind};
use crate::{archive, index, pool};

/// At the pool's top level.
pub const DIR: &str = ".alp-system";
const IN_POOL: &str = "settings.json";
const BOX: &str = "backup.luks";
/// The container's own key, in the index.
const KEY_REL: &str = "keys/settings-backup.key";
/// This index made the backup, or took it back.
const TAKEN_REL: &str = "alp/settings-backup.taken";
/// The layout of the content.
const VERSION: u64 = 1;
/// More than settings ever need; a larger file is not ours.
const IN_POOL_MAX: u64 = 2 << 20;
/// After a failed write (a full or failing disk) the next try.
const RETRY: Duration = Duration::from_secs(3600);

/// How alpd's settings are read and taken back.
pub struct Settings<'a> {
    pub now: &'a dyn Fn() -> Value,
    pub take_back: &'a dyn Fn(&Value) -> Result<(), String>,
    /// The phones' part as JSON text (`phonekeys::kept`).
    pub phones: &'a dyn Fn() -> Option<Zeroizing<String>>,
    /// It comes back. What fails there is said there: nothing waits for it.
    pub phones_back: &'a dyn Fn(&Value),
}

/// The archive is also closed by `alpctl` (its unit's stop), so a lock
/// between processes stands beside [`ONE`].
const LOCK: &str = "/run/alp/settings-backup.lock";

/// One user of the backup at a time.
static ONE: Mutex<Memory> = Mutex::new(Memory {
    written: None,
    retry_at: None,
    password_done: false,
});
/// The password typed here does not open the earlier system's backup.
static OTHER_PASSWORD: AtomicBool = AtomicBool::new(false);

struct Memory {
    /// What the backup holds, once this run wrote or read it.
    written: Option<Zeroizing<Vec<u8>>>,
    retry_at: Option<Instant>,
    /// The container opens with the ALP-OS Password of now.
    password_done: bool,
}

/// Nobody else uses the backup while this is kept.
pub struct Held {
    memory: MutexGuard<'static, Memory>,
    _file: Option<fs::File>,
}

/// Waits until nothing of the backup is open, and keeps it so (the pool is
/// being closed). A lock file that cannot be made stops nobody: closing
/// the archive must not depend on it.
pub fn hold() -> Held {
    let memory = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(LOCK)
        .ok()
        .filter(|f| f.lock().is_ok());
    Held {
        memory,
        _file: file,
    }
}

/// The ALP-OS Password was changed: the container follows at the next
/// [`password_typed`].
pub fn password_changed() {
    ONE.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .password_done = false;
}

/// The backup of one archive, by its paths (tests use folders).
struct Place {
    dir: PathBuf,
    key: PathBuf,
    taken: PathBuf,
    encrypted: bool,
    mapper: PathBuf,
}

/// The open archive's backup; `None` while there is none to keep: no
/// archive on its own disks, not open, or read-only (a disk is missing).
fn place() -> Option<Place> {
    if !index::is_open() || pool::is_degraded() || !pool::top_is_there() {
        return None;
    }
    paths()
}

fn paths() -> Option<Place> {
    let rec = pool::record()?;
    archive::is_open().then(|| Place {
        dir: Path::new(pool::TOP_MNT).join(DIR),
        key: index::path(KEY_REL),
        taken: index::path(TAKEN_REL),
        encrypted: rec.encrypted,
        mapper: "/dev/mapper".into(),
    })
}

impl Place {
    fn file(&self) -> PathBuf {
        self.dir.join(if self.encrypted { IN_POOL } else { BOX })
    }

    fn the_box(&self) -> BackupBox {
        BackupBox {
            file: self.file(),
            mapper: self.mapper.clone(),
        }
    }

    /// A backup from an earlier system, not taken back yet.
    fn earlier(&self) -> bool {
        !self.taken.is_file() && self.file().is_file()
    }

    fn note_taken(&self) -> Result<(), String> {
        if self.taken.is_file() {
            return Ok(());
        }
        index::write_atomic(&self.taken, "1\n")
    }

    fn make_dir(&self) -> Result<(), String> {
        fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())
    }

    /// A backup nothing could be taken back from: it may be the only one, so
    /// the next one is not written over it (QA R01). It stays beside it as it
    /// is, the first such file only.
    fn keep_aside(&self) -> Result<(), String> {
        let from = self.file();
        let mut to = from.clone().into_os_string();
        to.push(".unreadable");
        let to = PathBuf::from(to);
        if to.exists() {
            return Ok(());
        }
        eprintln!("alpd: the settings' backup that could not be read is kept beside the new one");
        fs::rename(from, to).map_err(|e| e.to_string())
    }

    fn read_in_pool(&self) -> Result<Zeroizing<Vec<u8>>, String> {
        let f = self.file();
        let n = fs::metadata(&f).map_err(|e| e.to_string())?.len();
        if n > IN_POOL_MAX {
            return Err("the settings' backup is too large".into());
        }
        fs::read(&f).map(Zeroizing::new).map_err(|e| e.to_string())
    }
}

/// The content of a backup now.
fn content(s: &Settings) -> Zeroizing<Vec<u8>> {
    let phones = (s.phones)();
    let phones = phones.as_ref().map_or("null", |p| p.as_str());
    let settings = (s.now)();
    Zeroizing::new(
        format!(r#"{{"version":{VERSION},"settings":{settings},"phones":{phones}}}"#).into_bytes(),
    )
}

/// The settings and the phones' part in a backup's content. A later
/// version's are taken too: each setting is checked on its own when it is
/// taken back.
fn parts_in(content: &[u8]) -> Result<(Value, Value), String> {
    let mut v: Value = serde_json::from_slice(content)
        .map_err(|_| "the settings' backup cannot be read".to_string())?;
    let mut part = |k: &str| v.get_mut(k).map(Value::take).unwrap_or_default();
    Ok((part("settings"), part("phones")))
}

/// Every minute: takes an earlier system's settings back where that needs
/// no password, and writes the backup when a setting changed.
pub fn tick(s: &Settings) {
    let mut held = hold();
    let m = &mut held.memory;
    let Some(p) = place() else {
        return;
    };
    if m.retry_at.is_some_and(|t| Instant::now() < t) {
        return;
    }
    if let Err(e) = step(&p, s, m, &mut System) {
        eprintln!("alpd: settings' backup: {e}");
        m.retry_at = Some(Instant::now() + RETRY);
    }
}

fn step(p: &Place, s: &Settings, m: &mut Memory, r: &mut dyn Run) -> Result<(), String> {
    if p.encrypted {
        if p.earlier() {
            restore(p, s, &p.read_in_pool()?)?;
        }
        let now = content(s);
        if m.written.as_ref() == Some(&now) {
            return Ok(());
        }
        if !p.file().is_file() || p.read_in_pool()? != now {
            write(|| {
                p.make_dir()?;
                pool::write_atomic(&p.file(), &now, 0o600)
            })?;
        }
        p.note_taken()?;
        m.written = Some(now);
        return Ok(());
    }
    // Made only with the typed password (`password_typed`).
    let the_box = p.the_box();
    if p.earlier() || !the_box.exists() {
        return Ok(());
    }
    let Some(key) = kept_key(p) else {
        return Ok(());
    };
    let now = content(s);
    if m.written.as_ref() == Some(&now) {
        return Ok(());
    }
    let there = match &m.written {
        Some(w) => w.clone(),
        None => match the_box.read(r, By::Key(&key)).map_err(|e| e.to_string())? {
            Some(t) => t,
            // Another key's: made again when the password is typed.
            None => return Ok(()),
        },
    };
    if there != now {
        write(|| the_box.update(r, &key, &now).map_err(|e| e.to_string()))?;
    }
    m.written = Some(now);
    Ok(())
}

/// The ALP-OS `password` was typed and is right. An archive without
/// encryption: an earlier system's backup that it opens is taken back, and
/// the container is made, or made again after a password change.
pub fn password_typed(password: &str, s: &Settings) -> Result<(), String> {
    let mut held = hold();
    let m = &mut held.memory;
    let Some(p) = place().filter(|p| !p.encrypted) else {
        return Ok(());
    };
    // No ALP-OS Password (ADR 0016): what is typed there is the phones'.
    if m.password_done || index::protection() == "none" {
        return Ok(());
    }
    // A sign-in's late run never brings a changed password back.
    index::check(password)
        .map_err(|e| format!("the password does not open the index now ({})", e.key))?;
    with_password(&p, password, s, m, &mut System)
}

fn with_password(
    p: &Place,
    password: &str,
    s: &Settings,
    m: &mut Memory,
    r: &mut dyn Run,
) -> Result<(), String> {
    let the_box = p.the_box();
    if p.earlier() {
        let found = the_box
            .read(r, By::Password(password))
            .map_err(|e| e.to_string())?;
        OTHER_PASSWORD.store(found.is_none(), Ordering::SeqCst);
        let Some(found) = found else {
            return Ok(());
        };
        restore(p, s, &found)?;
    }
    let kept = kept_key(p);
    if let Some(k) = &kept
        && the_box.exists()
        && the_box.key_opens(r, k).map_err(|e| e.to_string())?
        && the_box
            .password_opens(r, password)
            .map_err(|e| e.to_string())?
    {
        m.password_done = true;
        return Ok(());
    }
    // A new key each time: whoever kept the old container and its key
    // cannot open the new one.
    let key = UnlockKey::generate().map_err(|e| e.to_string())?;
    let now = content(s);
    write(|| {
        p.make_dir()?;
        let old = kept;
        index::store_key_at(&p.key, &key)?;
        the_box
            .make(r, &key, password, &now)
            .map_err(|e| e.to_string())
            .inspect_err(|_| {
                // The old container stays, so its key does too.
                if let Some(k) = &old {
                    let _ = index::store_key_at(&p.key, k);
                }
            })
    })?;
    p.note_taken()?;
    m.written = Some(now);
    m.password_done = true;
    Ok(())
}

fn kept_key(p: &Place) -> Option<UnlockKey> {
    index::kept_key_at(&p.key)
}

fn restore(p: &Place, s: &Settings, found: &[u8]) -> Result<(), String> {
    match parts_in(found) {
        Ok((settings, mut phones)) => {
            if settings.is_object() {
                (s.take_back)(&settings)?;
                eprintln!("alpd: the settings kept on the archive were taken back");
            } else {
                p.keep_aside()?;
            }
            if phones.is_object() {
                (s.phones_back)(&phones);
            }
            crate::phonekeys::wipe(&mut phones);
        }
        Err(e) => {
            eprintln!("alpd: {e}");
            p.keep_aside()?;
        }
    }
    p.note_taken()
}

/// Reported on Home (ADR 0061) only while something is written.
fn write(f: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    let w = work::begin(Kind::SettingsBackup);
    let done = f();
    match done {
        Ok(()) => w.done(),
        Err(_) => w.failed(),
    }
    done
}

/// Settings from an earlier system wait for the ALP-OS Password of then.
pub fn waiting() -> bool {
    pool::record().is_some_and(|r| !r.encrypted)
        && (OTHER_PASSWORD.load(Ordering::SeqCst) || index::protection() == "none")
        && paths().is_some_and(|p| p.earlier())
}

/// The earlier system's ALP-OS `password`: `Ok(false)` when it is not the
/// one. The container gets this system's password at the next sign-in.
pub fn earlier_password(password: &str, s: &Settings) -> Result<bool, String> {
    let _held = hold();
    let Some(p) = place().filter(Place::earlier) else {
        return Err("no earlier settings wait".into());
    };
    let Some(found) = p
        .the_box()
        .read(&mut System, By::Password(password))
        .map_err(|e| e.to_string())?
    else {
        return Ok(false);
    };
    restore(&p, s, &found)?;
    Ok(true)
}

/// Go on without the earlier system's settings.
pub fn leave_earlier() -> Result<(), String> {
    let _held = hold();
    match place().filter(Place::earlier) {
        Some(p) => p.note_taken(),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alp_storage::backup_box::MAPPER;
    use alp_storage::pool::Out;
    use serde_json::json;
    use std::cell::RefCell;

    /// cryptsetup as `backup_box` uses it: the two slots stand in a file
    /// beside the container; while it is open its content is a file.
    struct Fake(PathBuf, Option<PathBuf>);

    impl Fake {
        fn slots(file: &Path) -> PathBuf {
            file.with_extension("slots")
        }
    }

    impl Run for Fake {
        fn run(&mut self, _: &str, args: &[String], stdin: Option<&[u8]>) -> Out {
            let input = String::from_utf8_lossy(stdin.unwrap_or(b"")).into_owned();
            let last = PathBuf::from(args.last().unwrap());
            let dev = self.0.join(MAPPER);
            let mut code = 0;
            match args[0].as_str() {
                "luksFormat" => fs::write(Self::slots(&last), format!("{input}\n")).unwrap(),
                "luksAddKey" => {
                    let (k, pw) = input.split_at(64);
                    fs::write(Self::slots(&last), format!("{k}\n{pw}")).unwrap();
                }
                "luksDump" => {}
                "open" => {
                    let test = args.iter().any(|a| a == "--test-passphrase");
                    let file = if test {
                        last
                    } else {
                        PathBuf::from(&args[args.len() - 2])
                    };
                    // A new file takes the old one's name: its slots too.
                    let slots = [Self::slots(&file), self.0.join("backup.slots")];
                    let slots = slots.iter().find_map(|s| fs::read_to_string(s).ok());
                    let n = usize::from(args.iter().any(|a| a == "--key-slot=1"));
                    if slots.unwrap().lines().nth(n) != Some(input.as_str()) {
                        code = 2;
                    } else if !test {
                        fs::copy(&file, &dev).unwrap();
                        self.1 = Some(file);
                    }
                }
                _ => {
                    fs::copy(&dev, self.1.take().unwrap()).unwrap();
                    fs::remove_file(&dev).unwrap();
                }
            }
            Out {
                ok: code == 0,
                code: Some(code),
                stdout: "Keyslots:\n  0: luks2\n  1: luks2\n".into(),
                stderr: String::new(),
            }
        }
    }

    /// One archive and the systems that open it.
    struct Home {
        dir: PathBuf,
        encrypted: bool,
    }

    impl Home {
        fn new(name: &str, encrypted: bool) -> Self {
            let dir = std::env::temp_dir().join(format!("alp-sb-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Home { dir, encrypted }
        }
        /// The archive as the system with the index `n` sees it.
        fn system(&self, n: u8) -> Place {
            Place {
                dir: self.dir.join("pool/.alp-system"),
                key: self.dir.join(format!("index{n}/keys/k.key")),
                taken: self.dir.join(format!("index{n}/alp/taken")),
                encrypted: self.encrypted,
                mapper: self.dir.clone(),
            }
        }
        fn run(&self) -> Fake {
            Fake(self.dir.clone(), None)
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn memory() -> Memory {
        Memory {
            written: None,
            retry_at: None,
            password_done: false,
        }
    }

    const PHONES: &str = r#"{"files":{},"remote":false}"#;

    /// Runs `f` with settings that start as `v`; what they are afterwards.
    fn with(v: Value, f: impl FnOnce(&Settings) -> Result<(), String>) -> Value {
        let at = RefCell::new(v);
        f(&Settings {
            now: &|| at.borrow().clone(),
            take_back: &|k| {
                at.replace(k.clone());
                Ok(())
            },
            phones: &|| Some(Zeroizing::new(PHONES.into())),
            phones_back: &|k| assert_eq!(k.to_string(), PHONES),
        })
        .unwrap();
        at.into_inner()
    }

    #[test]
    fn an_encrypted_archive_brings_them_back_without_a_password() {
        let h = Home::new("enc", true);
        let (a, mut r) = (h.system(1), h.run());
        let mut m = memory();
        with(json!({"x": 1}), |s| step(&a, s, &mut m, &mut r));
        with(json!({"x": 2}), |s| step(&a, s, &mut m, &mut r));
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&a.dir), mode(&a.file())), (0o700, 0o600));
        // Another system disk: taken back before anything is written.
        let b = h.system(2);
        assert!(b.earlier());
        let got = with(json!({"x": 0}), |s| step(&b, s, &mut memory(), &mut r));
        assert_eq!(got, json!({"x": 2}));
        assert!(!b.earlier());
        // Not again: what changes there stays.
        let got = with(json!({"x": 3}), |s| step(&b, s, &mut memory(), &mut r));
        assert_eq!(got, json!({"x": 3}));
        assert_eq!(
            parts_in(&b.read_in_pool().unwrap()).unwrap().0,
            json!({"x": 3})
        );
    }

    #[test]
    fn without_encryption_only_the_password_of_then_opens_them() {
        let h = Home::new("plain", false);
        let (a, mut r) = (h.system(1), h.run());
        let mut m = memory();
        // Nothing is written before the password was typed.
        with(json!({"x": 1}), |s| step(&a, s, &mut m, &mut r));
        assert!(!a.file().exists());
        with(json!({"x": 1}), |s| {
            with_password(&a, "first one", s, &mut m, &mut r)
        });
        with(json!({"x": 2}), |s| step(&a, s, &mut m, &mut r));

        // Another system with another password: nothing changes.
        let b = h.system(2);
        let mut n = memory();
        let before = fs::read(b.file()).unwrap();
        let got = with(json!({"x": 0}), |s| {
            with_password(&b, "second one", s, &mut n, &mut r)?;
            step(&b, s, &mut n, &mut r)
        });
        assert_eq!(got, json!({"x": 0}));
        assert!(b.earlier());
        assert!(fs::read(b.file()).unwrap() == before);
        // The same password: they are back, and the container is this
        // system's from then on.
        let got = with(json!({"x": 0}), |s| {
            with_password(&b, "first one", s, &mut n, &mut r)
        });
        assert_eq!(got, json!({"x": 2}));
        assert!(!b.earlier() && n.password_done);
        assert!(
            b.the_box()
                .key_opens(&mut r, &kept_key(&b).unwrap())
                .unwrap()
        );
        assert!(
            !b.the_box()
                .key_opens(&mut r, &kept_key(&a).unwrap())
                .unwrap()
        );
    }

    #[test]
    fn the_container_follows_a_password_change() {
        let h = Home::new("change", false);
        let (a, mut r) = (h.system(1), h.run());
        let mut m = memory();
        for pw in ["first one", "second one"] {
            m.password_done = false;
            with(json!({"x": 1}), |s| {
                with_password(&a, pw, s, &mut m, &mut r)
            });
        }
        let b = a.the_box();
        assert!(b.password_opens(&mut r, "second one").unwrap());
        assert!(!b.password_opens(&mut r, "first one").unwrap());
    }

    #[test]
    fn a_damaged_backup_changes_nothing_and_stays_beside_the_new_one() {
        let h = Home::new("bad", true);
        let (a, mut r) = (h.system(1), h.run());
        a.make_dir().unwrap();
        for bad in ["", "{", "[]", r#"{"version": 1}"#, r#"{"settings": 3}"#] {
            fs::write(a.file(), bad).unwrap();
            let _ = fs::remove_file(&a.taken);
            let aside = PathBuf::from(format!("{}.unreadable", a.file().display()));
            let _ = fs::remove_file(&aside);
            let got = with(json!({"x": 1}), |s| step(&a, s, &mut memory(), &mut r));
            assert_eq!(fs::read_to_string(&aside).unwrap(), bad);
            assert_eq!(got, json!({"x": 1}));
            assert_eq!(
                parts_in(&a.read_in_pool().unwrap()).unwrap().0,
                json!({"x": 1})
            );
        }
    }
}
