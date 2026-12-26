// SPDX-License-Identifier: AGPL-3.0-or-later
//! Giving a finished copy its name without ever replacing a file that is
//! already there (audit K035-01, K028-02).

use std::fs;
use std::io::{Error, ErrorKind};
use std::path::Path;

/// Moves `from` to `to`; `to` must not exist. A hard link is created first:
/// the kernel refuses it when the name is taken, so nothing is replaced even
/// when another writer made that name a moment ago. A file system without
/// hard links (FAT, exFAT) falls back to a check and a rename.
pub fn no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::hard_link(from, to) {
        Ok(()) => fs::remove_file(from),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Err(e),
        Err(_) => {
            // No hard links here: the best that can be done is to look first.
            if fs::symlink_metadata(to).is_ok() {
                return Err(Error::from(ErrorKind::AlreadyExists));
            }
            fs::rename(from, to)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(n: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("alp-publish-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_free_name_is_taken_and_the_source_is_gone() {
        let d = dir("free");
        fs::write(d.join("a"), "new").unwrap();
        no_replace(&d.join("a"), &d.join("b")).unwrap();
        assert_eq!(fs::read_to_string(d.join("b")).unwrap(), "new");
        assert!(!d.join("a").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_taken_name_is_never_replaced() {
        let d = dir("taken");
        fs::write(d.join("a"), "new").unwrap();
        fs::write(d.join("b"), "old").unwrap();
        let e = no_replace(&d.join("a"), &d.join("b")).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(d.join("b")).unwrap(), "old");
        assert!(d.join("a").exists());
        let _ = fs::remove_dir_all(&d);
    }
}
