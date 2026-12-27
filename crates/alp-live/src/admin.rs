// SPDX-License-Identifier: AGPL-3.0-or-later
//! The maintenance login `admin` (docs/security/admin-account.md): its
//! password hash lives on the stick (`/var/lib/alp/live/admin.pwd`, 0600,
//! `admin:$y$…`), checked by pam_pwdfile on tty2 only. For the alpha the
//! password is the one that unlocks the index (ADR 0011). The hash is made
//! by [`HASH_ARGS`]; the password goes to its stdin only.

use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::archive::STATE_DIR;

/// How the hash is made. It lies outside the encrypted part of the disk and
/// is made of the password that opens the archive, so a guess must cost
/// about what it costs at the disk's own lock (argon2id, 256 MB): `9` takes
/// 256 MB and a third of a second; the default is over ten times cheaper.
const HASH_ARGS: [&str; 3] = ["--method=yescrypt", "--rounds=9", "--stdin"];

pub fn pwd_file() -> String {
    format!("{STATE_DIR}/live/admin.pwd")
}

/// One pwdfile line for `admin`, if `hash` is a whole yescrypt hash:
/// `$y$<settings>$<salt>$<hash>`, in the letters such a hash is written in.
pub fn line(hash: &str) -> Option<String> {
    let h = hash.trim();
    let parts: Vec<&str> = h.strip_prefix("$y$")?.split('$').collect();
    let whole = parts.len() == 3
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"./".contains(&b))
        });
    whole.then(|| format!("admin:{h}\n"))
}

pub fn set_password(password: &str) -> Result<(), String> {
    crate::archive::state_ready()?;
    let mut c = Command::new("mkpasswd")
        .args(HASH_ARGS)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("mkpasswd: {e}"))?;
    // A password is short: it fits in the pipe whether it is read or not.
    let given = c.stdin.take().map(|mut i| i.write_all(password.as_bytes()));
    let o = c.wait_with_output().map_err(|e| format!("mkpasswd: {e}"))?;
    if let Some(Err(e)) = given {
        return Err(format!("mkpasswd: {e}"));
    }
    let l = line(&String::from_utf8_lossy(&o.stdout))
        .filter(|_| o.status.success())
        .ok_or("mkpasswd gave no hash")?;
    // One change at a time: two calls must not write the same temporary file
    // (one could rename it while the other still writes).
    static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = WRITING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let path = pwd_file();
    let tmp = format!("{path}.tmp");
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    f.write_all(l.as_bytes())
        .and_then(|()| f.sync_all())
        .map_err(|e| e.to_string())?;
    fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    // It applies from here on: a folder that cannot be flushed is no reason
    // to say that the password was not changed.
    let kept = fs::File::open(Path::new(&path).parent().unwrap_or(Path::new("/")))
        .and_then(|d| d.sync_all());
    if let Err(e) = kept {
        eprintln!("alpd: maintenance login: not flushed yet: {}", e.kind());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    /// The hash is as dear to guess as the disk's lock (skipped where
    /// `mkpasswd` is not there).
    #[test]
    fn a_guess_at_the_maintenance_login_is_dear() {
        let Ok(o) = std::process::Command::new("mkpasswd")
            .args(super::HASH_ARGS)
            .stdin(std::process::Stdio::null())
            .output()
        else {
            return;
        };
        let h = String::from_utf8_lossy(&o.stdout).into_owned();
        assert!(h.starts_with("$y$jD"), "{h}");
        assert!(super::line(&h).is_some());
    }

    #[test]
    fn only_yescrypt_lines() {
        assert_eq!(
            super::line("$y$j9T$abc$def\n").as_deref(),
            Some("admin:$y$j9T$abc$def\n")
        );
        assert!(super::line("$6$salt$x").is_none());
        assert!(super::line("$y$a:b").is_none());
    }

    #[test]
    fn admin_helpers_edges() {
        fn assert_none(input: &str) {
            assert!(
                super::line(input).is_none(),
                "line should be None for input: {input:?}"
            );
        }
        fn assert_some(input: &str, expected: &str) {
            assert!(
                super::line(input).is_some(),
                "line should be Some for input: {input:?}"
            );
            assert_eq!(
                super::line(input).unwrap(),
                expected,
                "line output mismatch for input: {input:?}"
            );
        }

        // Empty and whitespace only strings.
        assert_none("");
        assert_none("   \n");

        // Strings that start with `$y$` but contain forbidden characters.
        assert_none("$y$hash:more");
        assert_none("$y$hash\nmore");
        assert_none("$y$hash:\nmore");

        // Strings that do not start with `$y$`.
        assert_none("not$y$hash");

        // Cut off: never written, or nobody could sign in with it.
        assert_none("$y$");
        assert_none("$y$j9T$abc");
        assert_none("$y$j9T$abc$");

        // Long valid hash.
        let long_hash = format!("$y$j9T$abc${}", "a".repeat(1000));
        let expected_long = format!("admin:{}\n", long_hash);
        assert_some(&long_hash, &expected_long);

        // Not the letters of a hash.
        assert_none("$y$j9T$abc$äöüß");

        // Hash with leading/trailing whitespace.
        let spaced_hash = "   $y$j9T$abc$hash   ";
        let expected_spaced = "admin:$y$j9T$abc$hash\n";
        assert_some(spaced_hash, expected_spaced);

        // Test `pwd_file` against the expected constant path.
        let expected_path = format!("{}/live/admin.pwd", crate::archive::STATE_DIR);
        assert_eq!(super::pwd_file(), expected_path, "pwd_file path mismatch");
    }
}
