// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Save log to USB" (demo 0.28 `notifications25`, `history24`): the
//! messages of the screen as a text file on a disk of the person's, to show
//! to somebody who helps.
//!
//! The file leaves the computer, and a password must never be in it (owner,
//! 2026-12-22). Looking for secrets in free text cannot promise that, so
//! there is no free text here at all: a message comes in as names (a text of
//! ALP-OS, an error, a code), and only a name that ALP-OS knows is written,
//! with ALP-OS's own words for it. What those words were filled with (names,
//! addresses, numbers) becomes "…". A [`Line`] can be made of nothing else.
//! A message about the Secret folder (ADR 0057) gets no line at all.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::Value;

use crate::fail::{Fail, catalog_title};
use crate::media;

/// Messages of one log at most.
pub const MOST: usize = 400;
/// A time before this (2020) is none: no message is that old.
const OLDEST: u64 = 1_577_836_800;
/// Instead of what a text was filled with.
const LEFT_OUT: &str = "\u{2026}";

/// A message as the screen names it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message {
    /// Seconds since 1970.
    time: u64,
    category: &'static str,
    level: &'static str,
    /// The key of its text in `en.json`.
    text: Option<&'static str>,
    /// alpd's name for an error.
    key: Option<String>,
    /// A code of the error catalog, and its title.
    code: Option<(&'static str, &'static str)>,
}

/// One line of the file: only [`file`] makes one, from words compiled in and
/// times.
#[derive(Debug, PartialEq, Eq)]
struct Line(String);

/// ALP-OS's own texts, with "…" for what they are filled with.
fn texts() -> &'static HashMap<String, String> {
    static MAP: OnceLock<HashMap<String, String>> = OnceLock::new();
    MAP.get_or_init(|| {
        let v: Value =
            serde_json::from_str(include_str!("../../../ui/live/i18n/en.json")).unwrap_or_default();
        v.as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.clone(), unfilled(v.as_str()?))))
            .collect()
    })
}

/// `Connected to {name}` becomes `Connected to …`, on one line.
fn unfilled(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, more)) = rest.split_once('{') {
        out.push_str(before);
        out.push_str(LEFT_OUT);
        rest = more.split_once('}').map_or("", |(_, after)| after);
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

const CATEGORIES: [(&str, &str); 4] = [
    ("network", "Network"),
    ("system", "System"),
    ("alerts", "Alerts"),
    ("access", "Access"),
];
const LEVELS: [(&str, &str); 3] = [("info", "Info"), ("warn", "Attention"), ("bad", "Problem")];

impl Message {
    /// From `{time, category, level, text, key, code}`. A name ALP-OS does
    /// not know is dropped, never passed on. `known`: is it the name of one of
    /// alpd's errors? `None`: it is about the Secret folder.
    pub fn read(v: &Value, known: &dyn Fn(&str) -> bool) -> Option<Self> {
        let of = |list: &[(&'static str, &'static str)], k: &str| {
            v[k].as_str()
                .and_then(|w| list.iter().find(|x| x.0 == w))
                .map_or("", |x| x.1)
        };
        let text = v["text"]
            .as_str()
            .and_then(|k| texts().get(k))
            .map(String::as_str);
        if text.is_some_and(|t| t.contains("Secret "))
            || ["text", "key"]
                .iter()
                .any(|k| v[k].as_str().is_some_and(|w| w.starts_with("secret.")))
        {
            return None;
        }
        Some(Self {
            time: v["time"].as_u64().filter(|t| *t >= OLDEST).unwrap_or(0),
            category: of(&CATEGORIES, "category"),
            level: of(&LEVELS, "level"),
            text,
            key: v["key"]
                .as_str()
                .filter(|k| known(k) || texts().contains_key(&format!("err.{k}")))
                .map(str::to_string),
            code: v["code"].as_str().and_then(catalog_title),
        })
    }
}

/// `2026-12-22 14:05`.
fn when(t: u64, zone: &dyn Fn(u64) -> i64) -> String {
    let t = t.saturating_add_signed(zone(t));
    crate::live::utc(t)[..16].to_string()
}

/// The whole file.
fn file(messages: &[Message], now: u64, zone: &dyn Fn(u64) -> i64) -> Vec<Line> {
    let mut lines = vec![
        Line(format!(
            "ALP-OS {} | {}",
            crate::update::running().map_or_else(String::new, |v| crate::update::display(&v)),
            when(now, zone)
        )),
        Line(format!(
            "Only sentences of ALP-OS itself are in this file. Names, addresses, numbers and \
             everything that was typed are left out ({LEFT_OUT})."
        )),
        Line(String::new()),
    ];
    for m in messages.iter().take(MOST) {
        // A time that has not come yet is none either.
        let time = if (OLDEST..=now + 86_400).contains(&m.time) {
            when(m.time, zone)
        } else {
            LEFT_OUT.into()
        };
        let mut parts = vec![time, m.category.into(), m.level.into()];
        parts.push(
            m.text
                .or(m.code.map(|c| c.1))
                .map_or_else(|| LEFT_OUT.into(), str::to_string),
        );
        parts.extend(m.key.clone());
        parts.extend(m.code.map(|c| c.0.to_string()));
        parts.retain(|p| !p.is_empty());
        lines.push(Line(parts.join(" | ")));
    }
    lines
}

/// Gives the file `new` its name, `ALP-OS log 2026-12-22.txt` (`what` is
/// "log"); the first that is free.
fn named(new: &Path, root: &Path, what: &str, day: &str) -> std::io::Result<PathBuf> {
    for n in 1..1000 {
        let name = if n == 1 {
            format!("ALP-OS {what} {day}.txt")
        } else {
            format!("ALP-OS {what} {day} ({n}).txt")
        };
        let at = root.join(name);
        match crate::publish::no_replace(new, &at) {
            Ok(()) => return Ok(at),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("no free name"))
}

fn write(root: &Path, day: &str, lines: &[Line]) -> std::io::Result<String> {
    let mut text = String::new();
    for l in lines {
        text.push_str(&l.0);
        // Opened on Windows as often as not.
        text.push_str("\r\n");
    }
    put(root, "log", day, &text)
}

fn put(root: &Path, what: &str, day: &str, text: &str) -> std::io::Result<String> {
    // Under its own name only when it is whole: half a log looks like one.
    let new = root.join(format!("ALP-OS {what} {day}.part"));
    let done = fs::File::create(&new)
        .and_then(|mut f| {
            f.write_all(text.as_bytes())?;
            f.sync_all()
        })
        .and_then(|()| named(&new, root, what, day));
    let at = done.inspect_err(|_| {
        let _ = fs::remove_file(&new);
    })?;
    Ok(at
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned())
}

/// The disk is prepared as for an export; its words are about files.
fn own_words(f: Fail) -> Fail {
    match f.key {
        "export.busy" => Fail::new(
            "media.busy",
            "Files are being copied to a disk now. Save the log when that is done.",
        ),
        _ => f,
    }
}

/// Writes the messages to the disk `media`; the file's name. Nothing else on
/// the disk is touched, and it can be unplugged afterwards. `zone`: seconds
/// from UTC at a time.
pub fn save(media: &str, messages: &[Message], zone: &dyn Fn(u64) -> i64) -> Result<String, Fail> {
    let now = crate::events::now();
    let day = when(now, zone)[..10].to_string();
    on_disk(media, &|root| write(root, &day, &file(messages, now, zone)))
}

/// Writes the report for whoever helps (`text`, [`crate::live::report_text`])
/// to the disk `media`; the file's name. Unlike the log it is free text: it
/// names networks and disks, and the screen says so.
pub fn save_report(media: &str, text: &str, zone: &dyn Fn(u64) -> i64) -> Result<String, Fail> {
    let day = when(crate::events::now(), zone)[..10].to_string();
    let text = text.replace('\n', "\r\n");
    on_disk(media, &|root| put(root, "report", &day, &text))
}

fn on_disk(media: &str, write: &dyn Fn(&Path) -> std::io::Result<String>) -> Result<String, Fail> {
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
    let w = media::mount_rw(media).map_err(own_words)?;
    let name = write(&w.root).map_err(|e| gone(e.to_string()))?;
    w.finish().map_err(gone)?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn known(k: &str) -> bool {
        k == "media.busy"
    }

    fn lines(v: &[Value]) -> Vec<String> {
        let m: Vec<Message> = v.iter().filter_map(|v| Message::read(v, &known)).collect();
        file(&m, 1_766_412_300, &|_| 7200)
            .into_iter()
            .map(|l| l.0)
            .collect()
    }

    #[test]
    fn a_message_is_written_with_the_words_of_alp_os() {
        let l = lines(&[
            json!({"time": 1_766_412_300, "category": "network", "level": "bad",
                   "text": "home3.network.wifi_on", "key": "media.busy", "code": "ALP-STO-127"}),
            json!({"time": 1_766_412_300, "category": "alerts", "level": "warn", "code": "ALP-STO-127"}),
        ]);
        assert!(
            l[0].starts_with("ALP-OS ") && l[0].ends_with(" | 2025-12-22 16:05"),
            "{}",
            l[0]
        );
        let words = &texts()["home3.network.wifi_on"];
        assert!(words.contains(LEFT_OUT) && !words.contains('{'));
        assert_eq!(
            l[3],
            format!("2025-12-22 16:05 | Network | Problem | {words} | media.busy | ALP-STO-127")
        );
        let (_, title) = catalog_title("ALP-STO-127").unwrap();
        assert_eq!(
            l[4],
            format!("2025-12-22 16:05 | Alerts | Attention | {title} | ALP-STO-127")
        );
    }

    #[test]
    fn a_running_export_is_told_in_words_about_the_log() {
        let f = own_words(Fail::new("export.busy", "An export is running already."));
        assert_eq!(f.key, "media.busy");
        assert!(f.message.contains("log"));
        let f = own_words(Fail::new("media.gone", "It is gone."));
        assert_eq!((f.key, f.message.as_str()), ("media.gone", "It is gone."));
    }

    /// The rule: whatever comes in, wherever, a secret does not get into
    /// the file. There is no filter to go round: unknown is dropped.
    #[test]
    fn a_password_cannot_get_into_the_file() {
        for secret in [
            "hunter2",
            "correct horse battery staple",
            "482913",
            "alparchive-chain:2:abandon-ability-able-about-above-absent-absorb-abstract",
            "abandon ability able about",
            "password hunter2",
            "Wi-Fi key is x9y8",
            "ABCD-1234-EF56",
            "home3.network.wifi_on hunter2",
            "media.busy.hunter2",
            "ALP-STO-127 hunter2",
        ] {
            for field in [
                "time", "category", "level", "text", "key", "code", "detail", "lines",
            ] {
                let mut m = json!({});
                m[field] = secret.into();
                assert_eq!(lines(&[m])[3], "… | …", "{field}: {secret}");
            }
        }
    }

    #[test]
    fn nothing_tells_of_the_secret_folder() {
        for m in [
            json!({"text": "secret.deleted"}),
            json!({"key": "secret.not_deleted", "time": 1_766_412_300}),
            json!({"text": "secret.locked", "key": "media.busy"}),
        ] {
            assert_eq!(lines(std::slice::from_ref(&m)).len(), 3, "{m}");
        }
        assert!(texts().iter().all(|(k, t)| !t.contains("Secret folder")
            || Message::read(&json!({"text": k}), &known).is_none()));
    }

    #[test]
    fn a_number_is_no_time() {
        for t in [
            0,
            4711,
            482_913,
            1_577_836_799,
            1_766_500_000,
            99_999_999_999,
            u64::MAX,
        ] {
            assert_eq!(lines(&[json!({ "time": t })])[3], "… | …", "{t}");
        }
    }

    #[test]
    fn what_a_text_was_filled_with_is_left_out() {
        assert_eq!(unfilled("Connected to {name}"), "Connected to …");
        assert_eq!(unfilled("{a} and {b}\nnext"), "… and … next");
        assert_eq!(unfilled("no end {a"), "no end …");
        assert!(texts().len() > 1000);
        assert!(texts().values().all(|t| !t.contains(['{', '\n', '\r'])));
    }

    #[test]
    fn a_file_is_never_replaced() {
        let d = std::env::temp_dir().join(format!("alp-logsave-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let l = [Line("one".into()), Line("two".into())];
        assert_eq!(
            write(&d, "2026-12-22", &l).unwrap(),
            "ALP-OS log 2026-12-22.txt"
        );
        assert_eq!(
            write(&d, "2026-12-22", &l).unwrap(),
            "ALP-OS log 2026-12-22 (2).txt"
        );
        let t = fs::read_to_string(d.join("ALP-OS log 2026-12-22.txt")).unwrap();
        assert_eq!(t, "one\r\ntwo\r\n");
        fs::remove_dir_all(&d).unwrap();
    }
}
