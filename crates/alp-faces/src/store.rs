// SPDX-License-Identifier: AGPL-3.0-or-later
//! Saving what the family taught the system.
//!
//! The file lives in the encrypted index ([`DEFAULT_PATH`]), next to the
//! other secrets of `/var/lib/alp-index/alp`, so it is opened and closed
//! with the archive's keys and never sits unencrypted on a disk (ADR 0052,
//! decision 5). It holds names and face numbers only: no embeddings, no
//! pictures. Embeddings stay in the photo service's database, which is in
//! the same encrypted index.
//!
//! Format, one record per line (version 1):
//!
//! ```text
//! alp-faces-knowledge 1
//! next <next person id>
//! person <id> <hidden 0|1> <name as UTF-8 hex>
//! confirmed <face> <person>
//! rejected <face> <person>
//! notface <face>
//! ```
//!
//! Writing is atomic (temporary file, flush to disk, rename, flush the
//! folder), so a power cut leaves either the old file or the new one.

use crate::family::{Knowledge, Person};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// Where the file lives on the box (inside the encrypted index).
pub const DEFAULT_PATH: &str = "/var/lib/alp-index/alp/faces/knowledge.txt";

const HEADER: &str = "alp-faces-knowledge 1";

#[derive(Debug)]
pub enum StoreError {
    Io(io::Error),
    /// The file is not a version-1 knowledge file, or a line is damaged.
    Format {
        line: usize,
        reason: &'static str,
    },
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "face knowledge file: {e}"),
            Self::Format { line, reason } => {
                write!(f, "face knowledge file, line {line}: {reason}")
            }
        }
    }
}

impl std::error::Error for StoreError {}

impl From<io::Error> for StoreError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// The text form of `k`.
#[must_use]
pub fn encode(k: &Knowledge) -> String {
    let mut s = format!("{HEADER}\nnext {}\n", k.next_person);
    for (id, p) in &k.people {
        let hex: String = p.name.bytes().map(|b| format!("{b:02x}")).collect();
        s.push_str(&format!("person {id} {} {hex}\n", u8::from(p.hidden)));
    }
    for (f, p) in &k.confirmed {
        s.push_str(&format!("confirmed {f} {p}\n"));
    }
    for (f, p) in &k.rejected {
        s.push_str(&format!("rejected {f} {p}\n"));
    }
    for f in &k.not_faces {
        s.push_str(&format!("notface {f}\n"));
    }
    s
}

/// Reads the text form. Confirmations of people that are not in the file
/// are a format error, so a damaged file is never half-used.
pub fn decode(text: &str) -> Result<Knowledge, StoreError> {
    let bad = |line: usize, reason: &'static str| StoreError::Format { line, reason };
    let mut lines = text.lines().enumerate();
    match lines.next() {
        Some((_, HEADER)) => {}
        _ => return Err(bad(1, "not a version-1 face knowledge file")),
    }
    let mut k = Knowledge::default();
    let mut max_id = 0;
    for (n, line) in lines {
        let n = n + 1;
        let parts: Vec<&str> = line.split(' ').collect();
        let num = |i: usize| {
            parts
                .get(i)
                .and_then(|v| v.parse::<u64>().ok())
                .ok_or(bad(n, "bad number"))
        };
        match parts.first().copied() {
            Some("next") if parts.len() == 2 => k.next_person = num(1)?,
            Some("person") if parts.len() == 4 || parts.len() == 3 => {
                let id = num(1)?;
                let hidden = match parts[2] {
                    "0" => false,
                    "1" => true,
                    _ => return Err(bad(n, "bad hidden flag")),
                };
                let name = parts
                    .get(3)
                    .map_or(Ok(String::new()), |h| unhex(h).ok_or(bad(n, "bad name")))?;
                max_id = max_id.max(id);
                k.people.insert(id, Person { name, hidden });
            }
            Some("confirmed") if parts.len() == 3 => {
                k.confirmed.insert(num(1)?, num(2)?);
            }
            Some("rejected") if parts.len() == 3 => {
                k.rejected.insert((num(1)?, num(2)?));
            }
            Some("notface") if parts.len() == 2 => {
                k.not_faces.insert(num(1)?);
            }
            Some("") if parts.len() == 1 => {}
            _ => return Err(bad(n, "unknown record")),
        }
    }
    if k.confirmed.values().any(|p| !k.people.contains_key(p)) {
        return Err(bad(0, "confirmation of a person not in the file"));
    }
    let next = max_id.checked_add(1).ok_or(bad(0, "bad number"))?;
    k.next_person = k.next_person.max(next);
    Ok(k)
}

fn unhex(h: &str) -> Option<String> {
    if !h.len().is_multiple_of(2) {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..h.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(h.get(i..i + 2)?, 16).ok())
        .collect();
    String::from_utf8(bytes?).ok()
}

/// Loads the file; a missing file is an empty [`Knowledge`].
pub fn load(path: &Path) -> Result<Knowledge, StoreError> {
    match fs::read_to_string(path) {
        Ok(t) => decode(&t),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Knowledge::default()),
        Err(e) => Err(e.into()),
    }
}

/// Saves atomically, readable by the owner only (0600). The folder must
/// already exist (it is created with the index).
pub fn save(path: &Path, k: &Knowledge) -> Result<(), StoreError> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let tmp = tmp_path(dir, name);
    // A leftover tmp file (power cut, older build) may have a wider mode or be
    // a symlink: remove it, then create a fresh one. `create_new` (O_EXCL)
    // never follows a symlink, so the 0600 mode always applies.
    remove_if_there(&tmp)?;
    {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(encode(k).as_bytes())?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

fn tmp_path(dir: &Path, name: &std::ffi::OsStr) -> std::path::PathBuf {
    dir.join(format!(".{}.tmp", name.to_string_lossy()))
}

fn remove_if_there(p: &Path) -> io::Result<()> {
    match fs::remove_file(p) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Removes the file and any leftover tmp copy (face recognition turned off),
/// then syncs the folder so the names do not come back after a power cut.
/// Missing files are fine.
pub fn erase(path: &Path) -> Result<(), StoreError> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if let Some(name) = path.file_name() {
        remove_if_there(&tmp_path(dir, name))?;
    }
    remove_if_there(path)?;
    match File::open(dir) {
        Ok(d) => d.sync_all()?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    fn sample() -> Knowledge {
        let mut k = Knowledge::default();
        let a = k.new_person("σβΓα Rina");
        let b = k.new_person("Dad");
        k.people.get_mut(&b).unwrap().hidden = true;
        k.confirm(10, a).unwrap();
        k.confirm(11, b).unwrap();
        k.reject(12, a);
        k.mark_not_a_face(13);
        k
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("alp-faces-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn text_round_trip_keeps_everything() {
        let k = sample();
        let back = decode(&encode(&k)).unwrap();
        assert_eq!(back, k);
        assert!(
            !encode(&k).contains("Rina"),
            "names are hex, never raw text in the file"
        );
    }

    #[test]
    fn damaged_files_are_refused() {
        assert!(decode("something else\n").is_err());
        assert!(decode(&format!("{HEADER}\nperson x 0 41\n")).is_err());
        assert!(decode(&format!("{HEADER}\nperson 1 2 41\n")).is_err());
        assert!(decode(&format!("{HEADER}\nperson 1 0 4\n")).is_err());
        assert!(decode(&format!("{HEADER}\nconfirmed 5 9\n")).is_err());
        assert!(decode(&format!("{HEADER}\nsurprise\n")).is_err());
    }

    #[test]
    fn next_id_never_goes_back() {
        let mut k = decode(&format!("{HEADER}\nnext 1\nperson 7 0 41\n")).unwrap();
        assert_eq!(k.new_person("B"), 8);
    }

    #[test]
    fn save_load_erase_on_disk() {
        let d = temp_dir("store");
        let p = d.join("knowledge.txt");
        assert_eq!(load(&p).unwrap(), Knowledge::default());
        let k = sample();
        save(&p, &k).unwrap();
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(load(&p).unwrap(), k);
        assert!(!d.join(".knowledge.txt.tmp").exists());
        // Saving again replaces the file.
        let mut k2 = k.clone();
        let first = *k2.people.keys().next().unwrap();
        k2.delete_person(first).unwrap();
        save(&p, &k2).unwrap();
        assert_eq!(load(&p).unwrap(), k2);
        erase(&p).unwrap();
        erase(&p).unwrap();
        assert!(!p.exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn leftover_tmp_files_never_widen_the_mode_or_survive_erase() {
        let d = temp_dir("leftover");
        let p = d.join("knowledge.txt");
        let tmp = d.join(".knowledge.txt.tmp");
        // A world-readable leftover tmp file must not pass its mode on.
        fs::write(&tmp, "old names").unwrap();
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644)).unwrap();
        save(&p, &sample()).unwrap();
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // A symlink at the tmp path is replaced, not followed.
        let outside = d.join("outside.txt");
        fs::write(&outside, "keep").unwrap();
        std::os::unix::fs::symlink(&outside, &tmp).unwrap();
        save(&p, &sample()).unwrap();
        assert_eq!(fs::read_to_string(&outside).unwrap(), "keep");
        assert!(!fs::symlink_metadata(&p).unwrap().file_type().is_symlink());
        // Erase removes a leftover tmp copy too (power cut during save).
        fs::write(&tmp, "names").unwrap();
        erase(&p).unwrap();
        assert!(!p.exists());
        assert!(!tmp.exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn default_path_is_inside_the_encrypted_index() {
        assert!(DEFAULT_PATH.starts_with("/var/lib/alp-index/"));
    }
}
