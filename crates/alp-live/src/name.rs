// SPDX-License-Identifier: AGPL-3.0-or-later
//! The archive's name (demo 0.28 `name`, Settings > Backup Disk "Rename
//! archive"): what the family calls it, such as "Bill's ALP-Archive".
//!
//! The name lives inside the archive ([`FILE`]), so it goes with the disk
//! and an encrypted archive never shows it to a stranger. Two small files on
//! ALP-OS's own state stand beside it: the name chosen in setup, waiting for
//! an archive to be made ([`WAITING`], gone once it is), and the last name
//! seen ([`SEEN`]), for the screens while the disk is away. That state is not
//! encrypted, so only an archive without encryption leaves its name there.
//! An archive that has a name keeps it: a restore never takes the name typed
//! for a new one.

use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use crate::archive;

// Values of the Linux headers (as in `media.rs`).
const O_NOFOLLOW: i32 = 0o400_000;
const O_NONBLOCK: i32 = 0o4_000;
/// A link where a file was expected.
const ELOOP: i32 = 40;

/// In the archive's own root, beside the photo service's folder.
const FILE: &str = "archive-name";
/// Relative to [`archive::STATE_DIR`]; the install carries it to the new
/// system, "Delete everything" removes both.
pub const WAITING: &str = "live/archive-name-new";
pub const SEEN: &str = "live/archive-name";

/// The longest name, in characters (the demo's field).
pub const MAX: usize = 40;

/// A name as it is kept: single spaces, nothing around it, no control
/// characters and none that turn the writing direction of the text after
/// it. `None`: nothing left, or too long.
pub fn clean(s: &str) -> Option<String> {
    let turns = |c: char| {
        matches!(c, '\u{200e}' | '\u{200f}' | '\u{061c}' | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' | '\u{2028}' | '\u{2029}' | '\u{feff}')
    };
    let spaced: String = s
        .chars()
        .filter(|c| !turns(*c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let name = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
    (!name.is_empty() && name.chars().count() <= MAX).then_some(name)
}

/// A name file: `Ok(None)` when there is none or it holds no usable name.
/// The archive may come from another computer: links are not followed and
/// only the first bytes are read.
fn read(path: &Path) -> std::io::Result<Option<String>> {
    let f = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW | O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound || e.raw_os_error() == Some(ELOOP) => {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    if !f.metadata()?.is_file() {
        return Ok(None);
    }
    let mut b = Vec::new();
    f.take(4 * MAX as u64 + 2).read_to_end(&mut b)?;
    Ok(std::str::from_utf8(&b).ok().and_then(clean))
}

/// Written beside it, synced, then moved over it.
fn write(path: &Path, name: &str) -> Result<(), String> {
    let said = |e: std::io::Error| format!("{}: {e}", path.display());
    let dir = path.parent().unwrap_or(Path::new("/"));
    let tmp = path.with_extension("tmp");
    // One at a time: they share the name of the new file.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    remove(&tmp)?;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&tmp)
        .map_err(said)?;
    f.write_all(name.as_bytes())
        .and_then(|()| f.write_all(b"\n"))
        .and_then(|()| f.sync_all())
        .and_then(|()| fs::rename(&tmp, path))
        .and_then(|()| fs::File::open(dir)?.sync_all())
        .map_err(said)
}

fn remove(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(format!("{}: {e}", path.display())),
        _ => Ok(()),
    }
}

/// Where the three files are.
struct Places {
    files: PathBuf,
    state: PathBuf,
}

impl Places {
    fn here() -> Self {
        Self {
            files: PathBuf::from(archive::FILES_MNT),
            state: PathBuf::from(archive::STATE_DIR),
        }
    }

    fn choose(&self, name: Option<&str>) -> Result<(), String> {
        let p = self.state.join(WAITING);
        match name {
            Some(n) => write(&p, n),
            None => remove(&p),
        }
    }

    /// The archive just opened: its own name counts; without one it gets
    /// the name that waited.
    /// `open_to_all`: the archive is not encrypted, so its name may stay on
    /// the state as well.
    fn settle(&self, open_to_all: bool) -> Result<Option<String>, String> {
        let (inside, waiting, seen) = (
            self.files.join(FILE),
            self.state.join(WAITING),
            self.state.join(SEEN),
        );
        let own = read(&inside).map_err(|e| format!("{}: {e}", inside.display()))?;
        let name = match own {
            Some(n) => Some(n),
            // One that cannot be read now is not "none": it would go below.
            None => match read(&waiting).map_err(|e| format!("{}: {e}", waiting.display()))? {
                Some(n) => {
                    write(&inside, &n)?;
                    Some(n)
                }
                None => None,
            },
        };
        remove(&waiting)?;
        match &name {
            Some(_) if !open_to_all => remove(&seen)?,
            Some(n) if read(&seen).ok().flatten().as_ref() != Some(n) => write(&seen, n)?,
            Some(_) => {}
            None => remove(&seen)?,
        }
        Ok(name)
    }

    fn rename(&self, name: &str) -> Result<(), String> {
        write(&self.files.join(FILE), name)
    }
}

/// The name of the archive that is open, by the mount it was read from.
static OPEN: Mutex<Option<Known>> = Mutex::new(None);
/// The mount (device and inode) and the name read from it.
type Known = ((u64, u64), Option<String>);

fn open_name() -> std::sync::MutexGuard<'static, Option<Known>> {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The name typed in setup, for the archive made next (`None`: none was
/// given; an older one does not stay behind).
pub fn choose(name: Option<&str>) -> Result<(), String> {
    Places::here().choose(name)
}

/// The open archive's name. It is read once each time an archive opens.
pub fn of_open() -> Option<String> {
    let m = fs::metadata(archive::FILES_MNT).ok()?;
    let mount = (m.dev(), m.ino());
    let mut open = open_name();
    if let Some((at, name)) = &*open
        && *at == mount
    {
        return name.clone();
    }
    // No clear answer counts as encrypted.
    let open_to_all = matches!(crate::index::files_encrypted(), Ok(false));
    // Asked every few seconds: not tried again at once after a failure.
    static FAILED: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let mut failed = FAILED.lock().unwrap_or_else(PoisonError::into_inner);
    if failed.is_some_and(|t| t.elapsed() < AGAIN) {
        return last_seen();
    }
    match Places::here().settle(open_to_all) {
        Ok(name) => {
            *failed = None;
            *open = Some((mount, name.clone()));
            name
        }
        Err(e) => {
            // A full or read-only disk: the screens show the last name until
            // the disk takes it.
            eprintln!("alpd: the archive's name: {e}");
            *failed = Some(std::time::Instant::now());
            last_seen()
        }
    }
}

const AGAIN: std::time::Duration = std::time::Duration::from_secs(60);

/// The name an archive had when it was last open here.
pub fn last_seen() -> Option<String> {
    read(&Path::new(archive::STATE_DIR).join(SEEN)).ok()?
}

/// The name in the phone's pairing code. Every letter outside English takes
/// six signs or more there, so a long one is cut: the code stays coarse
/// enough for a phone to read from a screen.
pub fn for_code(name: &str) -> String {
    const SIGNS: usize = 120;
    let mut left = SIGNS;
    let mut out = String::new();
    for c in name.chars() {
        let signs = if c.is_ascii_alphanumeric() {
            1
        } else {
            3 * c.len_utf8()
        };
        if signs > left {
            break;
        }
        left -= signs;
        out.push(c);
    }
    out.trim_end().to_string()
}

/// The archive closed: the next one is read again.
pub fn closed() {
    *open_name() = None;
}

/// "Rename archive": the archive must be open.
pub fn rename(name: &str) -> Result<(), String> {
    let r = Places::here().rename(name);
    // Read again: what the disk holds now is what the screens show.
    closed();
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(test: &str) -> Places {
        let base = std::env::temp_dir().join(format!("alp-name-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let p = Places {
            files: base.join("files"),
            state: base.join("state"),
        };
        fs::create_dir_all(&p.files).unwrap();
        fs::create_dir_all(p.state.join("live")).unwrap();
        p
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(
            clean("  Bill's \n ALP-Archive "),
            Some("Bill's ALP-Archive".into())
        );
        assert_eq!(clean("οΒφθΓ μεπ"), Some("οΒφθΓ μεπ".into()));
        assert_eq!(clean("a\u{202e}b"), Some("ab".into()));
        assert_eq!(clean(" \t\u{200f}"), None);
        assert_eq!(clean(&"é".repeat(MAX)), Some("é".repeat(MAX)));
        assert_eq!(clean(&"é".repeat(MAX + 1)), None);
    }

    #[test]
    fn a_new_archive_gets_the_name_chosen_in_setup() {
        let p = places("new");
        assert_eq!(p.settle(true).unwrap(), None);
        p.choose(Some("Old try")).unwrap();
        p.choose(Some("Family")).unwrap();
        assert_eq!(p.settle(true).unwrap().as_deref(), Some("Family"));
        assert_eq!(
            read(&p.files.join(FILE)).unwrap().as_deref(),
            Some("Family")
        );
        assert_eq!(
            read(&p.state.join(SEEN)).unwrap().as_deref(),
            Some("Family")
        );
        assert!(!p.state.join(WAITING).exists());
        p.rename("Home").unwrap();
        assert_eq!(p.settle(true).unwrap().as_deref(), Some("Home"));
    }

    #[test]
    fn an_encrypted_archive_leaves_no_name_outside() {
        let p = places("encrypted");
        p.choose(Some("Family")).unwrap();
        // One that an earlier version left there goes as well.
        write(&p.state.join(SEEN), "Family").unwrap();
        assert_eq!(p.settle(false).unwrap().as_deref(), Some("Family"));
        assert!(!p.state.join(WAITING).exists());
        assert!(!p.state.join(SEEN).exists());
        p.rename("Home").unwrap();
        assert!(!p.state.join(SEEN).exists());
        assert_eq!(p.settle(false).unwrap().as_deref(), Some("Home"));
    }

    #[test]
    fn a_restored_archive_keeps_its_own_name() {
        let p = places("restored");
        write(&p.files.join(FILE), "Grandma").unwrap();
        p.choose(Some("Family")).unwrap();
        assert_eq!(p.settle(true).unwrap().as_deref(), Some("Grandma"));
        assert!(!p.state.join(WAITING).exists());
        // Another archive, made before names: not the last one's name.
        fs::remove_file(p.files.join(FILE)).unwrap();
        assert_eq!(p.settle(true).unwrap(), None);
        assert!(!p.state.join(SEEN).exists());
    }

    #[test]
    fn the_code_holds_a_short_name_whole() {
        assert_eq!(for_code("Bill's ALP-Archive"), "Bill's ALP-Archive");
        assert_eq!(for_code("οΒφθΓ μεπ"), "οΒφθΓ μεπ");
        assert_eq!(for_code(&"α".repeat(MAX)).chars().count(), 20);
    }

    #[test]
    fn a_link_in_the_archive_is_never_followed() {
        let p = places("link");
        let secret = p.state.join("secret");
        fs::write(&secret, "secret").unwrap();
        std::os::unix::fs::symlink(&secret, p.files.join(FILE)).unwrap();
        assert_eq!(p.settle(true).unwrap(), None);
        p.rename("Family").unwrap();
        assert_eq!(fs::read_to_string(&secret).unwrap(), "secret");
        // Nor one that waits where the new file is written first.
        std::os::unix::fs::symlink(&secret, p.files.join("archive-name.tmp")).unwrap();
        p.rename("Home").unwrap();
        assert_eq!(fs::read_to_string(&secret).unwrap(), "secret");
        assert_eq!(p.settle(true).unwrap().as_deref(), Some("Home"));
    }
}
