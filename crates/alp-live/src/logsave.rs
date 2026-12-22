// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Save log to USB" (demo 0.28 `notifications25`, `history24`): the
//! messages of the screen as a text file on a disk of the person's, to show
//! to somebody who helps.
//!
//! The file leaves the computer, so nothing secret may be in it. The
//! messages are written without secrets already; this module does not rely on
//! it and takes out what looks like one ([`clean`]): recovery words, keys,
//! tokens, sign-in links, and whatever follows "password:". Rather a word too
//! many removed than one too few.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use bip39::Language;

use crate::fail::{Fail, display_safe};
use crate::media;

/// Lines of one log, and characters of one line, at most.
pub const MOST_LINES: usize = 400;
const MOST_CHARS: usize = 1000;
/// So many recovery words one after the other are no sentence. (The
/// shortest code has eight.)
const WORDS: usize = 5;
const GONE: &str = "[removed]";

/// Names of secrets: what follows them, with `:` or `=`, goes.
const NAMES: [&str; 13] = [
    "password",
    "passwd",
    "passphrase",
    "pwd",
    "secret",
    "token",
    "key",
    "apikey",
    "psk",
    "cookie",
    "authorization",
    "bearer",
    "words",
];

/// One line, safe to give away.
pub fn clean(line: &str) -> String {
    let line = display_safe(line, MOST_CHARS);
    // The parts of a line stay parts: nothing goes past the next "|".
    line.split('|')
        .map(clean_part)
        .collect::<Vec<_>>()
        .join("|")
}

fn clean_part(part: &str) -> String {
    let part = after_names(part);
    let mut out: Vec<String> = Vec::new();
    // Recovery words in a row, and where they began.
    let mut row = 0;
    for w in part.split(' ') {
        let bare: String = w
            .chars()
            .filter(|c| c.is_alphabetic())
            .collect::<String>()
            .to_lowercase();
        if bare.is_empty() && !w.is_empty() {
            // "1." between words does not end a row; it is no word either.
            out.push(token(w));
            row += usize::from(row > 0);
            continue;
        }
        if !w.is_empty() && Language::English.find_word(&bare).is_some() {
            row += 1;
            out.push(w.into());
            if row >= WORDS {
                let from = out.len() - row;
                for o in &mut out[from..] {
                    *o = GONE.into();
                }
            }
        } else {
            row = 0;
            out.push(token(w));
        }
    }
    out.dedup_by(|a, b| a == GONE && b == GONE);
    out.join(" ")
}

/// Cuts what follows the name of a secret.
fn after_names(part: &str) -> String {
    let low = part.to_ascii_lowercase();
    let cut = low
        .char_indices()
        .filter(|(_, c)| matches!(c, ':' | '='))
        .find(|(at, _)| {
            let before = low[..*at].trim_end_matches([' ', '"', '\'']);
            NAMES.iter().any(|n| {
                before
                    .strip_suffix(n)
                    .is_some_and(|b| !b.ends_with(|c: char| c.is_ascii_alphabetic()) || *n != "key")
            })
        })
        .map(|(at, _)| at + 1);
    match cut {
        // Lower case of ASCII keeps every place.
        Some(at) if !part[at..].trim().is_empty() => format!("{} {GONE}", &part[..at]),
        _ => part.into(),
    }
}

/// One word: a link loses what follows its address, and what looks like a
/// key goes.
fn token(w: &str) -> String {
    if let Some(at) = w.find("://") {
        let rest = &w[at + 3..];
        let end = rest.find(['?', '#']).unwrap_or(rest.len());
        let (who, path) = rest[..end].split_once('/').unwrap_or((&rest[..end], ""));
        // `user:password@host`.
        let host = who.rsplit('@').next().unwrap_or(who);
        let path: Vec<String> = path.split('/').map(secret_or).collect();
        let more = if path.iter().all(String::is_empty) {
            String::new()
        } else {
            format!("/{}", path.join("/"))
        };
        return format!("{}://{host}{more}", &w[..at]);
    }
    w.split('/').map(secret_or).collect::<Vec<_>>().join("/")
}

fn secret_or(w: &str) -> String {
    if looks_secret(w) {
        GONE.into()
    } else {
        w.into()
    }
}

fn looks_secret(w: &str) -> bool {
    let w = w.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    let of_key = |c: char| c.is_ascii_alphanumeric() || "+/=_-.".contains(c);
    let letters = w.bytes().filter(u8::is_ascii_alphabetic).count();
    let digits = w.bytes().filter(u8::is_ascii_digit).count();
    // Keys, tokens, sums, ids.
    if w.len() >= 24 && w.chars().all(of_key) && letters > 0 && (digits > 0 || w.len() >= 40) {
        return true;
    }
    // Codes in groups: ABCD-1234-EF56 (but not 2026-12-22 or ALP-STO-122).
    let groups: Vec<&str> = w.split('-').collect();
    groups.len() >= 3
        && groups.iter().all(|g| {
            g.len() >= 4
                && g.bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        })
}

/// `ALP-OS log 2026-12-22.txt`; the first that is free.
fn free(root: &Path, day: &str) -> std::io::Result<(fs::File, PathBuf)> {
    for n in 1..1000 {
        let name = if n == 1 {
            format!("ALP-OS log {day}.txt")
        } else {
            format!("ALP-OS log {day} ({n}).txt")
        };
        let at = root.join(name);
        match fs::File::create_new(&at) {
            Ok(f) => return Ok((f, at)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("no free name"))
}

fn write(root: &Path, day: &str, lines: &[String]) -> std::io::Result<String> {
    let (mut f, at) = free(root, day)?;
    let mut text = String::new();
    for l in lines.iter().take(MOST_LINES) {
        text.push_str(&clean(l));
        // Opened on Windows as often as not.
        text.push_str("\r\n");
    }
    let done = f.write_all(text.as_bytes()).and_then(|()| f.sync_all());
    if let Err(e) = done {
        drop(f);
        let _ = fs::remove_file(&at);
        return Err(e);
    }
    Ok(at
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned())
}

/// Writes `lines` to the disk `media`; the file's name. Nothing else on the
/// disk is touched, and it can be unplugged afterwards.
pub fn save(media: &str, lines: &[String]) -> Result<String, Fail> {
    if crate::importjob::uses(media) {
        return Err(Fail::new(
            "media.busy",
            "Photos are being imported from this disk. Stop the import first.",
        ));
    }
    let gone = |e: String| {
        eprintln!("alpd: log to a disk: {e}");
        Fail::new(
            "log.save",
            "The log could not be written to this disk. Plug it in again, or use another one.",
        )
    };
    let w = media::mount_rw(media)?;
    let day = &crate::live::now_rfc3339()[..10];
    let name = write(&w.root, day, lines).map_err(|e| gone(e.to_string()))?;
    w.finish().map_err(gone)?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_lines_stay() {
        for l in [
            "2026-12-22 14:05 | Alerts | The disk is nearly full | WD Elements, 1.2 TB",
            "ALP-OS Password changed",
            "Phone paired: Pixel 8 (192.168.1.23)",
            "ALP-STO-122 | Check \"SanDisk Extreme\" | failed",
            "ALP-OS 0.3.0 was installed. You can use this computer now",
            "Could not read /var/lib/alp/live/prefs.json: No such file",
            "",
        ] {
            assert_eq!(clean(l), l);
        }
    }

    #[test]
    fn secrets_go() {
        let words = Language::English.word_list();
        let twelve = words[100..112].join(" ");
        let numbered = (0..8)
            .map(|n| format!("{}. {}", n + 1, words[n * 90]))
            .collect::<Vec<_>>()
            .join(" ");
        for (l, secret) in [
            (format!("Your words are {twelve} keep them"), words[105]),
            (format!("code: {numbered}"), words[90 * 5]),
            (words[7..15].join(" ").to_uppercase(), "ABUSE"),
            ("Wi-Fi password: correct horse 9".into(), "horse"),
            ("psk=\"hunter2 x\" ssid=Home".into(), "hunter2"),
            ("Password = hunter2".into(), "hunter2"),
            ("Authorization: Bearer abc.def".into(), "abc"),
            ("api_key=abcdef".into(), "abcdef"),
            ("token 9f86d081884c7d659a2feaa0c55ad015 used".into(), "9f86"),
            ("Kj8sLq0Zx7Yb3Nf5Tg1Hd6Wc+/=".into(), "Kj8s"),
            ("open http://alp.local/pair?code=4711#x".into(), "4711"),
            ("open https://me:pw1@alp.local/a".into(), "pw1"),
            (
                "http://alp.local/s/9f86d081884c7d659a2feaa0c55ad015/x".into(),
                "9f86",
            ),
            ("recovery code ABCD-1234-EF56".into(), "1234"),
        ] {
            let c = clean(&l);
            assert!(!c.contains(secret), "{l} -> {c}");
        }
        // Only the part with the secret goes.
        let c = clean("14:05 | password: x y | Alerts");
        assert_eq!(c, "14:05 | password: [removed]| Alerts");
    }

    #[test]
    fn tricks_in_a_line_do_nothing() {
        assert_eq!(clean("a\r\nb\u{202e}c"), "a??b?c");
        assert!(clean(&"é:".repeat(5000)).chars().count() <= MOST_CHARS);
        // Places in the text stay right with letters of more bytes.
        assert_eq!(clean("סיסמה password: אבג"), "סיסמה password: [removed]");
        assert_eq!(clean("İ password: abc"), "İ password: [removed]");
    }

    #[test]
    fn a_file_is_never_replaced() {
        let d = std::env::temp_dir().join(format!("alp-logsave-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let l = ["one".to_string(), "password: x".to_string()];
        assert_eq!(
            write(&d, "2026-12-22", &l).unwrap(),
            "ALP-OS log 2026-12-22.txt"
        );
        assert_eq!(
            write(&d, "2026-12-22", &l).unwrap(),
            "ALP-OS log 2026-12-22 (2).txt"
        );
        let t = fs::read_to_string(d.join("ALP-OS log 2026-12-22.txt")).unwrap();
        assert_eq!(t, "one\r\npassword: [removed]\r\n");
        fs::remove_dir_all(&d).unwrap();
    }
}
