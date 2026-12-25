// SPDX-License-Identifier: AGPL-3.0-or-later
//! What paired phones need to go on after the archive is opened on another
//! system (ADR 0041, amended): the server's identity and CA, the key for
//! remote access and the list of phones. [`crate::sysbackup`] keeps it on
//! the archive beside the settings, encrypted like them.
//!
//! The archive comes first: nothing here is on the way to the photos and
//! files. A part that is damaged or cannot be put back changes nothing,
//! and the phones are paired again.
//!
//! No password is in it, only the hash of each phone's own one, which counts
//! together with that phone's certificate (ADR 0073). A phone stays signed in at the photo service because that
//! sign-in comes back with the gallery's own database (ADR 0025).

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;
use zeroize::{Zeroize, Zeroizing};

use crate::immich::TLS_DIR;
use crate::pairing;

/// The files kept, in the order they take their place: the list of phones
/// last, since a system with paired phones takes nothing back. After a
/// power cut before that it all starts again.
const FILES: [&str; 8] = [
    "tunnel.seq",
    "tunnel.relay",
    "tunnel.key",
    "ca.seq",
    "ca.crt",
    "ca.key",
    "kid.key",
    DEVICES,
];
const DEVICES: &str = "devices.jsonl";
/// Without one of these no phone would know the server.
const NEEDED: [&str; 3] = ["kid.key", "ca.key", "ca.crt"];
/// Made from the kept files by `alp-live-tls`.
const MADE: [&str; 4] = ["server.crt", "server.key", "identity.json", "tunnel.json"];
/// More than any home's phones need; the settings must always have room.
const MAX: usize = 1 << 20;

/// What the caller still has to set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Back {
    /// The relay, when remote access was on.
    pub remote: Option<String>,
}

/// The phones' part as JSON text; `None` while there is nothing to keep.
/// `remote`: remote access is on.
pub fn kept(remote: bool) -> Option<Zeroizing<String>> {
    if !crate::index::is_open() {
        return None;
    }
    let _w = pairing::write_lock();
    kept_in(Path::new(TLS_DIR), remote)
}

/// Puts the phones' part back. `Ok(None)`: phones are paired with this
/// system already, so it stays as it is.
pub fn take_back(kept: &Value) -> Result<Option<Back>, String> {
    let _w = pairing::write_lock();
    take_back_in(Path::new(TLS_DIR), kept)
}

/// `alp-live-tls` changes these files too, under the same lock.
fn tool_lock(dir: &Path) -> std::io::Result<fs::File> {
    let f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(dir.join(".lock"))?;
    f.lock()?;
    Ok(f)
}

fn read(dir: &Path, name: &str) -> Option<Zeroizing<String>> {
    fs::read_to_string(dir.join(name)).ok().map(Zeroizing::new)
}

fn kept_in(dir: &Path, remote: bool) -> Option<Zeroizing<String>> {
    if !NEEDED.iter().all(|n| dir.join(n).is_file()) {
        return None;
    }
    let _tool = tool_lock(dir).ok()?;
    let texts: Vec<_> = FILES
        .iter()
        .filter_map(|n| Some((*n, read(dir, n)?)))
        .collect();
    let all: BTreeMap<&str, &str> = texts.iter().map(|(n, t)| (*n, t.as_str())).collect();
    if !NEEDED.iter().all(|n| all.contains_key(n)) {
        return None;
    }
    let files = Zeroizing::new(serde_json::to_string(&all).ok()?);
    if files.len() > MAX {
        eprintln!("alpd: the phones' part of the settings' backup is too large and left out");
        return None;
    }
    let strict = dir.join("strict").exists();
    Some(Zeroizing::new(format!(
        r#"{{"files":{},"strict":{strict},"remote":{remote}}}"#,
        files.as_str()
    )))
}

fn take_back_in(dir: &Path, kept: &Value) -> Result<Option<Back>, String> {
    let texts: BTreeMap<&str, &str> = FILES
        .iter()
        .filter_map(|n| Some((*n, kept["files"][*n].as_str()?)))
        .filter(|(n, t)| well_formed(n, t))
        .collect();
    if !NEEDED.iter().all(|n| texts.contains_key(n)) {
        return Err("a key is missing".into());
    }
    let relay = texts.get("tunnel.relay").map(|r| r.trim().to_string());
    let back = Back {
        remote: relay.filter(|_| kept["remote"] == true),
    };
    // Cut after the last file and before this was noted.
    // The list of phones comes last, so a cut before it leaves it out.
    if read(dir, "kid.key").is_some_and(|k| k.as_str() == texts["kid.key"])
        && (dir.join(DEVICES).is_file() || !texts.contains_key(DEVICES))
    {
        return Ok(Some(back));
    }
    if pairing::devices_in(dir).iter().any(|d| !d.revoked) {
        return Ok(None);
    }
    let io = |e: std::io::Error| e.to_string();
    let new = dir.join("back");
    let _ = fs::remove_dir_all(&new);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&new)
        .map_err(io)?;
    let done = put(dir, &new, &texts, kept["strict"] == true);
    let _ = fs::remove_dir_all(&new);
    done.map(|()| Some(back))
}

/// Text that `alp-live-tls` or alpd could have written; keys are checked
/// by openssl later.
fn well_formed(name: &str, text: &str) -> bool {
    match name {
        "tunnel.relay" => crate::prefs::relay_ok(text.trim()),
        "ca.seq" | "tunnel.seq" => {
            let n = text.split_whitespace().next().unwrap_or("");
            text.lines().count() == 1 && n.parse::<u32>().is_ok_and(|n| n > 0)
        }
        _ => !text.is_empty(),
    }
}

fn put(dir: &Path, new: &Path, texts: &BTreeMap<&str, &str>, strict: bool) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    for (n, t) in texts {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(if *n == "ca.crt" { 0o644 } else { 0o600 })
            .open(new.join(n))
            .map_err(io)?;
        f.write_all(t.as_bytes())
            .and_then(|()| f.sync_all())
            .map_err(io)?;
    }
    // One broken key here would keep every phone out for good.
    if !is_ed25519(&new.join("kid.key")) || !ca_fits(new) {
        return Err("a key cannot be used".into());
    }
    if texts.contains_key("tunnel.key") && !is_ed25519(&new.join("tunnel.key")) {
        // A new one is made; its number goes on from the kept one.
        fs::remove_file(new.join("tunnel.key")).map_err(io)?;
    }
    let _tool = tool_lock(dir).map_err(io)?;
    for n in MADE.iter().chain(&FILES) {
        match fs::remove_file(dir.join(n)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        }
    }
    if strict {
        fs::write(dir.join("strict"), "").map_err(io)?;
    }
    let sync = || fs::File::open(dir).and_then(|d| d.sync_all());
    for n in FILES {
        if n == DEVICES {
            sync().map_err(io)?;
        }
        if new.join(n).is_file() {
            fs::rename(new.join(n), dir.join(n)).map_err(io)?;
        }
    }
    sync().map_err(io)
}

fn openssl(args: &[&str], file: &Path) -> Option<Vec<u8>> {
    let out = Command::new("openssl")
        .args(args)
        .arg("-in")
        .arg(file)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    (out.status.success() && !out.stdout.is_empty()).then_some(out.stdout)
}

/// An Ed25519 key without a password (its public half in DER is this
/// header and 32 bytes, RFC 8410).
fn is_ed25519(key: &Path) -> bool {
    const HEADER: [u8; 12] = [
        0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
    ];
    openssl(
        &["pkey", "-passin", "pass:", "-pubout", "-outform", "DER"],
        key,
    )
    .is_some_and(|der| der.len() == 44 && der.starts_with(&HEADER))
}

fn ca_fits(dir: &Path) -> bool {
    let key = openssl(
        &["pkey", "-passin", "pass:", "-pubout"],
        &dir.join("ca.key"),
    );
    let cert = openssl(&["x509", "-noout", "-pubkey"], &dir.join("ca.crt"));
    key.is_some() && key == cert
}

/// Overwrites every text in `v` (keys were in it).
pub fn wipe(v: &mut Value) {
    match v {
        Value::String(s) => s.zeroize(),
        Value::Array(a) => a.iter_mut().for_each(wipe),
        Value::Object(o) => o.values_mut().for_each(wipe),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("alp-pk-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(&d).unwrap();
            Self(d)
        }
        /// The files of a server with one phone, made by openssl.
        fn server(name: &str) -> Self {
            let d = Self::new(name);
            let at = |n: &str| d.0.join(n).to_string_lossy().into_owned();
            let ssl = |args: &[&str]| {
                let out = Command::new("openssl").args(args).output().unwrap();
                assert!(out.status.success(), "{out:?}");
            };
            for k in ["kid.key", "tunnel.key"] {
                ssl(&["genpkey", "-algorithm", "ed25519", "-out", &at(k)]);
            }
            ssl(&[
                "req",
                "-x509",
                "-newkey",
                "ec",
                "-pkeyopt",
                "ec_paramgen_curve:prime256v1",
                "-noenc",
                "-subj",
                "/CN=home",
                "-keyout",
                &at("ca.key"),
                "-out",
                &at("ca.crt"),
            ]);
            d.put("ca.seq", "3 ab\n");
            d.put("tunnel.seq", "5 cd https://relay.example\n");
            d.put("tunnel.relay", "https://relay.example\n");
            d.put(DEVICES, PHONE);
            d
        }
        fn put(&self, n: &str, t: &str) {
            fs::write(self.0.join(n), t).unwrap();
        }
        fn text(&self, n: &str) -> Option<String> {
            fs::read_to_string(self.0.join(n)).ok()
        }
        fn kept(&self) -> Value {
            serde_json::from_str(&kept_in(&self.0, true).unwrap()).unwrap()
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const PHONE: &str = "{\"entry\":{\"serial\":\"10AB\",\"name\":\"Phone\"},\"sig\":\"x\"}\n";
    const GONE: &str = "{\"entry\":{\"serial\":\"10CD\",\"revoked\":true},\"sig\":\"y\"}\n";

    #[test]
    fn another_system_becomes_the_server_the_phones_know() {
        let a = Dir::server("a");
        a.put("strict", "");
        let b = Dir::server("b");
        b.put(DEVICES, GONE);
        b.put("server.crt", "of b");
        b.put("identity.json", "of b");
        let back = take_back_in(&b.0, &a.kept()).unwrap().unwrap();
        assert_eq!(back.remote.as_deref(), Some("https://relay.example"));
        for n in FILES {
            assert_eq!(b.text(n), a.text(n), "{n}");
        }
        assert!(b.0.join("strict").exists());
        for n in MADE.iter().chain(&["back"]) {
            assert!(!b.0.join(n).exists(), "{n}");
        }
        // Again, cut before it was noted: the same answer, nothing changes.
        b.put("server.crt", "made anew");
        assert_eq!(take_back_in(&b.0, &a.kept()), Ok(Some(back.clone())));
        assert_eq!(b.text("server.crt").unwrap(), "made anew");
        // Cut after the keys and before the list of phones, which is last.
        let list = fs::read(b.0.join(DEVICES)).unwrap();
        fs::remove_file(b.0.join(DEVICES)).unwrap();
        assert_eq!(take_back_in(&b.0, &a.kept()), Ok(Some(back)));
        assert_eq!(fs::read(b.0.join(DEVICES)).unwrap(), list);
        // On a system without any keys yet.
        let c = Dir::new("c");
        assert!(kept_in(&c.0, false).is_none());
        take_back_in(&c.0.join("tls"), &a.kept()).unwrap().unwrap();
        assert_eq!(kept_in(&c.0.join("tls"), true), kept_in(&a.0, true));
    }

    /// Runs the image's `alp-live-tls` on `d`; the published identity.
    fn tool(d: &Dir) -> Value {
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../image/extra/usr/lib/alp/alp-live-tls");
        let out = Command::new("sh")
            .arg(script)
            .arg("192.168.1.5")
            .env("ALP_TLS_DIR", &d.0)
            .env("ALP_TLS_PUB", d.0.join("pub"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_str(&d.text("pub/identity.json").unwrap()).unwrap()
    }

    #[test]
    fn the_certificate_maker_goes_on_with_the_same_identity() {
        let (a, b) = (Dir::new("i"), Dir::new("j"));
        a.put("tunnel.relay", "https://relay.example\n");
        let (was, other) = (tool(&a), tool(&b));
        assert_ne!(was["id"], other["id"]);
        take_back_in(&b.0, &a.kept()).unwrap().unwrap();
        assert_eq!(tool(&b), was);
        // A phone refuses a number that does not go up with a new key.
        let mut k = a.kept();
        k["files"]["tunnel.key"] = "x".into();
        let c = Dir::new("k");
        take_back_in(&c.0, &k).unwrap().unwrap();
        let now = tool(&c);
        assert_eq!((&now["id"], &now["seq"]), (&was["id"], &was["seq"]));
        assert_eq!(
            (&was["tunnel"]["seq"], &now["tunnel"]["seq"]),
            (&1.into(), &2.into())
        );
    }

    #[test]
    fn phones_paired_here_stay() {
        let (a, b) = (Dir::server("d"), Dir::server("e"));
        let before = kept_in(&b.0, false);
        assert_eq!(take_back_in(&b.0, &a.kept()), Ok(None));
        assert_eq!(kept_in(&b.0, false), before);
    }

    #[test]
    fn a_damaged_part_changes_nothing() {
        let (a, b) = (Dir::server("f"), Dir::server("g"));
        b.put(DEVICES, GONE);
        let before = kept_in(&b.0, false);
        let other = Dir::server("h").kept();
        for (file, text) in [
            ("kid.key", Value::Null),
            ("kid.key", "-----BEGIN PRIVATE KEY-----".into()),
            ("kid.key", a.kept()["files"]["ca.key"].clone()),
            ("ca.key", other["files"]["ca.key"].clone()),
            ("ca.crt", "".into()),
        ] {
            let mut k = a.kept();
            k["files"][file] = text;
            assert!(take_back_in(&b.0, &k).is_err(), "{file}");
            assert_eq!(kept_in(&b.0, false), before);
            assert!(!b.0.join("back").exists());
        }
        // Remote access alone is damaged: its key is made anew.
        let mut k = a.kept();
        k["files"]["tunnel.key"] = "x".into();
        k["files"]["tunnel.relay"] = "http://x".into();
        assert_eq!(take_back_in(&b.0, &k), Ok(Some(Back { remote: None })));
        assert_eq!(b.text("tunnel.key"), None);
        assert_eq!(b.text("tunnel.seq"), a.text("tunnel.seq"));
        assert_eq!(b.text(DEVICES), a.text(DEVICES));
    }

    #[test]
    fn nothing_stays_in_a_wiped_value() {
        let mut v = serde_json::json!({"a": ["key"], "b": {"c": "key"}, "d": 1});
        wipe(&mut v);
        assert!(!v.to_string().contains("key"));
    }
}
