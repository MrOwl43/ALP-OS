// SPDX-License-Identifier: AGPL-3.0-or-later
//! The settings' backup beside an archive that is not encrypted (ADR
//! 0041): a small LUKS2 container file. Only cryptsetup does cryptography
//! here. An encrypted archive needs none of this: there the backup is a
//! file inside the archive's own encryption.
//!
//! - Slot [`KEY_SLOT`]: a random key kept in the index, so the backup is
//!   kept in step without asking for the password.
//! - Slot [`PASSWORD_SLOT`]: the ALP-OS Password, at the index's cost.
//!
//! A backup is never changed in place: a new file is filled, synced and
//! then takes the old one's name, so a power cut leaves the old or the new
//! one. The content is written straight to the opened container (no file
//! system) and filled up with spaces to its end, so nothing of an older
//! content stays. Keys, the password and the content never reach argv, a
//! log or a file outside the container.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use alp_crypto::keys::{UNLOCK_KEY_HEX, UnlockKey};
use alp_hw::{HwError, Result};
use zeroize::Zeroizing;

use crate::pool::{Out, Run};
use crate::restart_unlock::{CHEAP_KDF, NO_TOKENS, WRONG_KEY, hex, opens, push_hex, secret_buf};

pub const KEY_SLOT: u8 = 0;
pub const PASSWORD_SLOT: u8 = 1;
const LABEL: &str = "alp-settings";
/// Its name while it is open (`/dev/mapper/<this>`).
pub const MAPPER: &str = "alp-settings";
/// The whole file; about 3 MiB of it hold the content.
const BYTES: u64 = 8 << 20;
/// The most content taken (far more than settings ever need).
pub const CONTENT_MAX: usize = 2 << 20;
const CODE: &str = "ALP-STO-005";

/// The settings' backup container at `file`, opened under `mapper`
/// (`/dev/mapper`; tests use a folder).
#[derive(Debug, Clone)]
pub struct BackupBox {
    pub file: PathBuf,
    pub mapper: PathBuf,
}

/// What opens the container.
#[derive(Clone, Copy)]
pub enum By<'a> {
    Key(&'a UnlockKey),
    Password(&'a str),
}

fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

fn error(detail: impl Into<String>) -> HwError {
    HwError {
        code: CODE,
        detail: detail.into(),
    }
}

fn fail(what: &str, out: &Out) -> HwError {
    error(format!("{what}: {}", out.stderr.trim()))
}

fn io(what: &str) -> impl Fn(std::io::Error) -> HwError + '_ {
    move |e| error(format!("{what}: {e}"))
}

impl BackupBox {
    pub fn exists(&self) -> bool {
        self.file.is_file()
    }

    fn next(&self) -> PathBuf {
        self.file.with_extension("new")
    }

    fn device(&self) -> PathBuf {
        self.mapper.join(MAPPER)
    }

    /// Does the key kept in the index open it?
    pub fn key_opens(&self, r: &mut dyn Run, key: &UnlockKey) -> Result<bool> {
        opens(r, &self.file.to_string_lossy(), KEY_SLOT, key)
    }

    /// Does the ALP-OS `password` open it?
    pub fn password_opens(&self, r: &mut dyn Run, password: &str) -> Result<bool> {
        password_opens(r, &self.file, password)
    }

    /// Make it anew with `key`, `password` and `content`. An older one
    /// stays until the new one is whole.
    pub fn make(
        &self,
        r: &mut dyn Run,
        key: &UnlockKey,
        password: &str,
        content: &[u8],
    ) -> Result<()> {
        if password.is_empty() || password.contains('\n') {
            return Err(error("the password must be one non-empty line"));
        }
        let new = self.next();
        self.fresh(&new)?;
        let made = self
            .format(r, &new, key, password)
            .and_then(|()| self.fill(r, &new, key, content))
            .and_then(|()| self.take_place(&new));
        if made.is_err() {
            let _ = fs::remove_file(&new);
        }
        made
    }

    /// Give it new `content`; the key slots stay as they are.
    pub fn update(&self, r: &mut dyn Run, key: &UnlockKey, content: &[u8]) -> Result<()> {
        let new = self.next();
        self.fresh(&new)?;
        let done = fs::copy(&self.file, &new)
            .map(drop)
            .map_err(io("copy the backup"))
            .and_then(|()| self.fill(r, &new, key, content))
            .and_then(|()| self.take_place(&new));
        if done.is_err() {
            let _ = fs::remove_file(&new);
        }
        done
    }

    /// Its content; `None`: `by` does not open it.
    pub fn read(&self, r: &mut dyn Run, by: By) -> Result<Option<Zeroizing<Vec<u8>>>> {
        if !self.open(r, &self.file, by, true)? {
            return Ok(None);
        }
        let mut text = secret_buf(BYTES as usize);
        let read = fs::File::open(self.device())
            .and_then(|f| f.take(BYTES).read_to_end(&mut text))
            .map_err(io("read the backup"));
        self.close(r)?;
        read?;
        let end = text.iter().rposition(|b| *b != b' ').map_or(0, |i| i + 1);
        text.truncate(end);
        Ok(Some(text))
    }

    /// An empty file only root can read, in place of a leftover.
    fn fresh(&self, new: &Path) -> Result<()> {
        match fs::remove_file(new) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(io("remove an unfinished backup")(e));
            }
            _ => {}
        }
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(new)
            .and_then(|f| f.set_len(BYTES))
            .map_err(io("make the backup"))
    }

    fn format(&self, r: &mut dyn Run, new: &Path, key: &UnlockKey, password: &str) -> Result<()> {
        let dev = new.to_string_lossy();
        let size = format!("--keyfile-size={UNLOCK_KEY_HEX}");
        let mut args = owned(&[
            "luksFormat",
            "--type",
            "luks2",
            "--batch-mode",
            "--label",
            LABEL,
            "--luks2-keyslots-size",
            "4m",
            &format!("--key-slot={KEY_SLOT}"),
            "--key-file=-",
            &size,
        ]);
        args.extend(owned(&CHEAP_KDF));
        args.push(dev.to_string());
        let out = r.run("cryptsetup", &args, Some(&hex(key)));
        if !out.ok {
            return Err(fail("luksFormat of the settings' backup", &out));
        }
        let mut input = secret_buf(UNLOCK_KEY_HEX + password.len() + 1);
        push_hex(&mut input, key);
        input.extend_from_slice(password.as_bytes());
        input.push(b'\n');
        let out = r.run(
            "cryptsetup",
            &owned(&[
                "luksAddKey",
                "--batch-mode",
                "--force-password",
                NO_TOKENS,
                "--key-file=-",
                &size,
                "--pbkdf",
                "argon2id",
                "--pbkdf-memory",
                crate::pool::SLOT_PBKDF_MEMORY_KIB,
                &format!("--new-key-slot={PASSWORD_SLOT}"),
                &dev,
            ]),
            Some(&input),
        );
        if !out.ok {
            return Err(fail("luksAddKey of the settings' backup", &out));
        }
        if !password_opens(r, new, password)? {
            return Err(error("the password does not open the new backup"));
        }
        Ok(())
    }

    fn fill(&self, r: &mut dyn Run, new: &Path, key: &UnlockKey, content: &[u8]) -> Result<()> {
        if content.len() > CONTENT_MAX {
            return Err(error("the settings are too large for their backup"));
        }
        if !self.open(r, new, By::Key(key), false)? {
            return Err(error("the kept key does not open the settings' backup"));
        }
        let wrote = write_whole(&self.device(), content).map_err(io("write the backup"));
        self.close(r)?;
        wrote
    }

    fn take_place(&self, new: &Path) -> Result<()> {
        fs::File::open(new)
            .and_then(|f| f.sync_all())
            .and_then(|()| fs::rename(new, &self.file))
            .and_then(|()| fs::File::open(self.file.parent().unwrap_or(Path::new("/")))?.sync_all())
            .map_err(io("keep the new backup"))
    }

    fn open(&self, r: &mut dyn Run, file: &Path, by: By, read_only: bool) -> Result<bool> {
        // Left open by an alpd that was stopped in the middle.
        if self.device().exists() {
            self.close(r)?;
        }
        let (slot, input) = match by {
            By::Key(k) => (KEY_SLOT, hex(k)),
            By::Password(p) if p.is_empty() || p.contains('\n') => return Ok(false),
            By::Password(p) => (PASSWORD_SLOT, Zeroizing::new(p.as_bytes().to_vec())),
        };
        let mut args = owned(&[
            "open",
            "--type",
            "luks2",
            NO_TOKENS,
            &format!("--key-slot={slot}"),
            "--key-file=-",
        ]);
        if read_only {
            args.push("--readonly".into());
        }
        args.push(file.to_string_lossy().into_owned());
        args.push(MAPPER.into());
        let out = r.run("cryptsetup", &args, Some(&input));
        match out.ok {
            true => Ok(true),
            false if out.code == Some(WRONG_KEY) => Ok(false),
            false => Err(fail("open the settings' backup", &out)),
        }
    }

    fn close(&self, r: &mut dyn Run) -> Result<()> {
        let out = r.run("cryptsetup", &owned(&["close", MAPPER]), None);
        if out.ok {
            Ok(())
        } else {
            Err(fail("close the settings' backup", &out))
        }
    }
}

fn password_opens(r: &mut dyn Run, file: &Path, password: &str) -> Result<bool> {
    if password.is_empty() || password.contains('\n') {
        return Ok(false);
    }
    let out = r.run(
        "cryptsetup",
        &owned(&[
            "open",
            "--test-passphrase",
            NO_TOKENS,
            &format!("--key-slot={PASSWORD_SLOT}"),
            "--key-file=-",
            &file.to_string_lossy(),
        ]),
        Some(password.as_bytes()),
    );
    match out.ok {
        true => Ok(true),
        false if out.code == Some(WRONG_KEY) => Ok(false),
        false => Err(fail("test the settings' backup", &out)),
    }
}

/// `content`, then spaces to the end of the device, all of it synced.
fn write_whole(dev: &Path, content: &[u8]) -> std::io::Result<()> {
    use std::io::{Seek, SeekFrom};
    let mut f = fs::OpenOptions::new().write(true).open(dev)?;
    let size = f.seek(SeekFrom::End(0))?;
    if (content.len() as u64) > size {
        return Err(std::io::ErrorKind::StorageFull.into());
    }
    f.seek(SeekFrom::Start(0))?;
    f.write_all(content)?;
    std::io::copy(
        &mut std::io::repeat(b' ').take(size - content.len() as u64),
        &mut f,
    )?;
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATA: usize = 3 << 20;

    /// cryptsetup as far as this module uses it: a "container" is a JSON
    /// line with its slots, then the content, in the file itself.
    struct Fake {
        dir: PathBuf,
        open: Option<PathBuf>,
        fail_at: Option<&'static str>,
        seen: Vec<String>,
    }

    fn say(ok: bool, code: i32, stdout: &str) -> Out {
        Out {
            ok,
            code: Some(code),
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }

    impl Fake {
        fn slots(file: &str) -> [String; 2] {
            let text = fs::read(file).unwrap();
            let head = String::from_utf8_lossy(&text[..400]).into_owned();
            let mut l = head.lines();
            [
                l.next().unwrap().to_string(),
                l.next().unwrap_or("").to_string(),
            ]
        }
        fn put(file: &str, slots: [&str; 2], content: &[u8]) {
            let mut b = format!("{}\n{}\n", slots[0], slots[1]).into_bytes();
            b.resize(400, b'\n');
            b.extend_from_slice(content);
            fs::write(file, b).unwrap();
        }
    }

    impl Run for Fake {
        fn run(&mut self, _: &str, args: &[String], stdin: Option<&[u8]>) -> Out {
            self.seen.push(args.join(" "));
            let input = String::from_utf8_lossy(stdin.unwrap_or(b"")).into_owned();
            let last = args.last().unwrap().clone();
            if self.fail_at == Some(args[0].as_str()) {
                return say(false, 4, "");
            }
            let dev = self.dir.join(MAPPER);
            match args[0].as_str() {
                "luksFormat" => {
                    Self::put(&last, [&input, ""], &vec![b'?'; DATA]);
                    say(true, 0, "")
                }
                "luksAddKey" => {
                    let (k, new) = input.split_at(UNLOCK_KEY_HEX);
                    assert_eq!(Self::slots(&last)[0], k);
                    Self::put(&last, [k, new.trim_end()], &vec![b'?'; DATA]);
                    say(true, 0, "")
                }
                "luksDump" => say(true, 0, "Keyslots:\n  0: luks2\n  1: luks2\nTokens:\n"),
                "open" => {
                    let test = args.iter().any(|a| a == "--test-passphrase");
                    let file = if test {
                        last.clone()
                    } else {
                        args[args.len() - 2].clone()
                    };
                    let n = usize::from(args.iter().any(|a| a == "--key-slot=1"));
                    if Self::slots(&file)[n] != input {
                        return say(false, WRONG_KEY, "");
                    }
                    if !test {
                        fs::write(&dev, &fs::read(&file).unwrap()[400..]).unwrap();
                        self.open = Some(file.into());
                    }
                    say(true, 0, "")
                }
                "close" => {
                    if let Some(f) = self.open.take() {
                        let f = f.to_string_lossy().into_owned();
                        let [a, b] = Self::slots(&f);
                        Self::put(&f, [&a, &b], &fs::read(&dev).unwrap());
                    }
                    fs::remove_file(&dev).unwrap();
                    say(true, 0, "")
                }
                x => panic!("{x}"),
            }
        }
    }

    fn place(name: &str) -> (Fake, BackupBox) {
        let dir = std::env::temp_dir().join(format!("alp-box-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let b = BackupBox {
            file: dir.join("backup.luks"),
            mapper: dir.clone(),
        };
        let f = Fake {
            dir,
            open: None,
            fail_at: None,
            seen: Vec::new(),
        };
        (f, b)
    }

    fn read(f: &mut Fake, b: &BackupBox, by: By) -> Option<String> {
        b.read(f, by)
            .unwrap()
            .map(|t| String::from_utf8(t.to_vec()).unwrap())
    }

    #[test]
    fn it_opens_with_the_key_and_with_the_password_only() {
        let (mut f, b) = place("open");
        let key = UnlockKey::generate().unwrap();
        b.make(&mut f, &key, "sesame street", b"{\"a\": 1}")
            .unwrap();
        assert_eq!(read(&mut f, &b, By::Key(&key)).unwrap(), "{\"a\": 1}");
        assert_eq!(
            read(&mut f, &b, By::Password("sesame street")).unwrap(),
            "{\"a\": 1}"
        );
        for wrong in ["", "sesame", "sesame street\n"] {
            assert_eq!(read(&mut f, &b, By::Password(wrong)), None);
            assert!(!b.password_opens(&mut f, wrong).unwrap());
        }
        let other = UnlockKey::generate().unwrap();
        assert!(!b.key_opens(&mut f, &other).unwrap());
        assert!(b.key_opens(&mut f, &key).unwrap());
        // Neither the password nor the key was ever an argument.
        let mut h = Vec::new();
        key.write_hex(&mut h).unwrap();
        let h = String::from_utf8(h).unwrap();
        assert!(
            f.seen
                .iter()
                .all(|a| !a.contains("sesame") && !a.contains(&h))
        );
        let _ = fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn a_shorter_content_leaves_nothing_of_the_longer_one() {
        let (mut f, b) = place("shorter");
        let key = UnlockKey::generate().unwrap();
        b.make(&mut f, &key, "sesame street", b"{\"relay\": \"long\"}")
            .unwrap();
        b.update(&mut f, &key, b"{}").unwrap();
        assert_eq!(read(&mut f, &b, By::Key(&key)).unwrap(), "{}");
        let whole = fs::read(&b.file).unwrap();
        assert!(!whole.windows(5).any(|w| w == b"relay"));
        assert!(b.password_opens(&mut f, "sesame street").unwrap());
        assert!(
            b.update(&mut f, &key, &vec![b'x'; CONTENT_MAX + 1])
                .is_err()
        );
        let _ = fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn a_failed_new_one_leaves_the_old_one_and_no_leftover() {
        let (mut f, b) = place("failed");
        let key = UnlockKey::generate().unwrap();
        b.make(&mut f, &key, "sesame street", b"{\"old\": 1}")
            .unwrap();
        for step in ["luksFormat", "luksAddKey", "open"] {
            f.fail_at = Some(step);
            let next = UnlockKey::generate().unwrap();
            assert!(b.make(&mut f, &next, "another one", b"{}").is_err());
            assert!(!b.next().exists(), "{step}");
        }
        f.fail_at = Some("open");
        assert!(b.update(&mut f, &key, b"{}").is_err());
        assert!(!b.next().exists());
        f.fail_at = None;
        assert_eq!(
            read(&mut f, &b, By::Password("sesame street")).unwrap(),
            "{\"old\": 1}"
        );
        let _ = fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn one_left_open_is_closed_first() {
        let (mut f, b) = place("left");
        let key = UnlockKey::generate().unwrap();
        b.make(&mut f, &key, "sesame street", b"{}").unwrap();
        fs::write(b.device(), b"stale").unwrap();
        assert_eq!(read(&mut f, &b, By::Key(&key)).unwrap(), "{}");
        let _ = fs::remove_dir_all(&f.dir);
    }
}
