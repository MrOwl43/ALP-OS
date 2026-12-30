// SPDX-License-Identifier: AGPL-3.0-or-later
//! The event log behind the error and event manager (T58 audit, review
//! R5): what alpd itself did to a disk, in a fixed form.
//!
//! The events live in alpd's memory (the last [`KEEP`]), so nothing outside
//! alpd can add one: a local process could write a journal line tagged
//! like ours, but not into this list. Each event is also written to alpd's
//! own journal (`ALP-EVENT …`, unit alpd.service) for the boot log.
//! Never a password, a token, a file name or a label: only the fields of
//! [`Event`].

use std::collections::VecDeque;
use std::io::Write;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// How many events are kept.
pub const KEEP: usize = 200;

/// When the recovery words were last replaced (seconds since 1970, nothing
/// else): the one event that outlives a restart, so nobody hides it by
/// restarting (owner, 2026-12-23).
const WORDS_REPLACED: &str = "/var/lib/alp/live/words-replaced";
/// How long that event is told.
const WORDS_REPLACED_SECS: u64 = 14 * 24 * 60 * 60;

/// One thing alpd did to a disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// Seconds since 1970 (UTC).
    pub at: u64,
    /// `disk.format`, `disk.check`, `disk.eject`, `recovery.replace` (no
    /// disk: `disk` empty, size 0) or `pool.check` (all photo disks:
    /// `disk` empty, size what was checked), `file_manager` (it closed after
    /// changes: `disk` empty).
    pub kind: &'static str,
    /// The disk's model, made safe for the screen.
    pub disk: String,
    pub size_bytes: u64,
    /// For a format: `quick` or `secure`, and the file system.
    pub mode: Option<&'static str>,
    pub fs: Option<&'static str>,
    /// `started`, `done`, `failed` or `stopped`; for `file_manager` how the
    /// disks were left: `written`, `saved`, `unwritten` or `pulled`.
    pub result: &'static str,
    /// The catalog code of a failure.
    pub code: Option<String>,
}

impl Event {
    pub fn json(&self) -> Value {
        json!({
            "at": self.at, "kind": self.kind, "disk": self.disk, "size_bytes": self.size_bytes,
            "mode": self.mode, "fs": self.fs, "result": self.result, "code": self.code,
        })
    }

    /// The journal line (fixed words only).
    pub fn line(&self) -> String {
        format!(
            "ALP-EVENT {} {} disk=\"{}\" size={} mode={} fs={} code={}",
            self.kind,
            self.result,
            self.disk,
            self.size_bytes,
            self.mode.unwrap_or("-"),
            self.fs.unwrap_or("-"),
            self.code.as_deref().unwrap_or("-"),
        )
    }
}

static LOG: Mutex<VecDeque<Event>> = Mutex::new(VecDeque::new());

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Add an event (the oldest goes beyond [`KEEP`]) and write its line.
pub fn record(mut e: Event) {
    e.disk = crate::fail::display_safe(&e.disk, 64).replace('"', "'");
    let line = e.line();
    let words = is_words_replaced(&e).then_some(e.at);
    {
        let mut log = LOG
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if log.len() >= KEEP {
            log.pop_front();
        }
        log.push_back(e);
    }
    // Kept above first: a journal that does not take it loses nothing.
    let _ = writeln!(std::io::stderr(), "{line}");
    if let Some(at) = words
        && let Err(why) = crate::pool::write_atomic(
            std::path::Path::new(WORDS_REPLACED),
            at.to_string().as_bytes(),
            0o644,
        )
    {
        eprintln!("alpd: the date of the new recovery words was not kept: {why}");
    }
}

/// `GET live/events`: oldest first.
pub fn recent_json() -> Value {
    let log = LOG
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let kept = std::fs::read_to_string(WORDS_REPLACED)
        .ok()
        .and_then(|t| t.trim().parse().ok());
    let list = told(log.iter().cloned().collect(), kept, now());
    json!({ "events": list.iter().map(Event::json).collect::<Vec<_>>() })
}

fn is_words_replaced(e: &Event) -> bool {
    e.kind == "recovery.replace" && e.result == "done"
}

/// The events to tell: replaced recovery words for [`WORDS_REPLACED_SECS`],
/// also those only the file still knows (`kept`). A clock that went back
/// never hides them.
fn told(mut list: Vec<Event>, kept: Option<u64>, now: u64) -> Vec<Event> {
    if let Some(at) = kept
        && !list.iter().any(|e| is_words_replaced(e) && e.at == at)
    {
        list.insert(
            0,
            Event {
                at,
                kind: "recovery.replace",
                disk: String::new(),
                size_bytes: 0,
                mode: None,
                fs: None,
                result: "done",
                code: None,
            },
        );
    }
    list.retain(|e| !is_words_replaced(e) || now < e.at.saturating_add(WORDS_REPLACED_SECS));
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(result: &'static str) -> Event {
        Event {
            at: 1,
            kind: "disk.format",
            disk: "SanDisk \"Extreme\"\u{202e}".into(),
            size_bytes: 10,
            mode: Some("quick"),
            fs: Some("exfat"),
            result,
            code: None,
        }
    }

    #[test]
    fn events_keep_a_fixed_form_and_the_last_200() {
        for _ in 0..(KEEP + 5) {
            record(ev("started"));
        }
        record(ev("done"));
        let v = recent_json();
        let list = v["events"].as_array().unwrap();
        assert_eq!(list.len(), KEEP);
        let last = list.last().unwrap();
        assert_eq!(last["result"], "done");
        // Device text is made safe; quotes cannot break the journal line.
        assert_eq!(last["disk"], "SanDisk 'Extreme'?");
        let keys: Vec<&String> = last.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            [
                "at",
                "code",
                "disk",
                "fs",
                "kind",
                "mode",
                "result",
                "size_bytes"
            ]
        );
        assert!(
            ev("failed")
                .line()
                .starts_with("ALP-EVENT disk.format failed disk=")
        );
    }

    #[test]
    fn replaced_words_are_told_for_14_days_also_after_a_restart() {
        const DAY: u64 = 24 * 60 * 60;
        let at = 1000 * DAY;
        let ats = |list, kept, now| -> Vec<u64> {
            told(list, kept, now).iter().map(|e: &Event| e.at).collect()
        };
        // After a restart the memory is empty and the file still knows.
        assert_eq!(ats(vec![], Some(at), at + 13 * DAY), [at]);
        assert!(is_words_replaced(&told(vec![], Some(at), at)[0]));
        assert_eq!(ats(vec![], Some(at), at - DAY), [at], "clock went back");
        assert!(ats(vec![], Some(at), at + 14 * DAY).is_empty());
        // Before a restart both know it: told once, and gone after 14 days.
        let mut e = ev("done");
        (e.kind, e.at) = ("recovery.replace", at);
        assert_eq!(ats(vec![e.clone()], Some(at), at + DAY), [at]);
        assert!(ats(vec![e], Some(at), at + 14 * DAY).is_empty());
        // Other events stay as they are.
        assert_eq!(ats(vec![ev("done")], None, at), [1]);
    }

    #[test]
    fn event_line_and_json_forms() {
        // Case 1: all Options are None
        let ev1 = Event {
            at: 5,
            kind: "disk.eject",
            disk: "sdb".into(),
            size_bytes: 0,
            mode: None,
            fs: None,
            result: "done",
            code: None,
        };
        let expected_line1 = "ALP-EVENT disk.eject done disk=\"sdb\" size=0 mode=- fs=- code=-";
        assert_eq!(ev1.line(), expected_line1);
        let expected_json1 = serde_json::json!({
            "at": 5,
            "kind": "disk.eject",
            "disk": "sdb",
            "size_bytes": 0,
            "mode": null,
            "fs": null,
            "result": "done",
            "code": null
        });
        assert_eq!(ev1.json(), expected_json1);

        // Case 2: all Options are Some
        let ev2 = Event {
            at: 7,
            kind: "disk.format",
            disk: "sdc".into(),
            size_bytes: 1000,
            mode: Some("secure"),
            fs: Some("ext4"),
            result: "failed",
            code: Some("ALP-STO-124".into()),
        };
        let expected_line2 = "ALP-EVENT disk.format failed disk=\"sdc\" size=1000 mode=secure fs=ext4 code=ALP-STO-124";
        assert_eq!(ev2.line(), expected_line2);
        let expected_json2 = serde_json::json!({
            "at": 7,
            "kind": "disk.format",
            "disk": "sdc",
            "size_bytes": 1000,
            "mode": "secure",
            "fs": "ext4",
            "result": "failed",
            "code": "ALP-STO-124"
        });
        assert_eq!(ev2.json(), expected_json2);

        // Disk text record: ensure no newlines and exactly one pair of double quotes in the line
        use crate::fail::display_safe;
        let disk = display_safe("a\nb\"c", 64).replace('"', "'");
        let ev3 = Event {
            at: 0,
            kind: "foo",
            disk: disk.clone(),
            size_bytes: 0,
            mode: None,
            fs: None,
            result: "bar",
            code: None,
        };
        let line3 = ev3.line();
        assert!(!line3.contains('\n'));
        assert!(line3.matches('"').count() == 2);
    }

    #[test]
    fn event_text_safety_edges() {
        // Test Event::line and json for recovery.replace with empty disk and size 0
        let ev = Event {
            at: 0,
            kind: "recovery.replace",
            disk: "".to_string(),
            size_bytes: 0,
            mode: None,
            fs: None,
            result: "done",
            code: None,
        };

        let expected_line = "ALP-EVENT recovery.replace done disk=\"\" size=0 mode=- fs=- code=-";
        assert_eq!(
            ev.line(),
            expected_line,
            "line format for recovery.replace with empty disk"
        );

        let expected_json = serde_json::json!({
            "at": 0,
            "kind": "recovery.replace",
            "disk": "",
            "size_bytes": 0,
            "mode": null,
            "fs": null,
            "result": "done",
            "code": null
        });
        assert_eq!(
            ev.json(),
            expected_json,
            "json format for recovery.replace with empty disk"
        );

        // Test disk text transformation for a string with quotes, newline and control characters
        let raw_disk = "disk\"name\n\x01\x02";
        let transformed = crate::fail::display_safe(raw_disk, 64).replace('"', "'");

        // After replacement, no double quotes should remain
        assert!(
            !transformed.contains('"'),
            "transformed should not contain double quotes"
        );
        // Original double quote should be replaced by single quote
        assert!(
            transformed.contains('\''),
            "transformed should contain single quote"
        );
        // No newline should be present
        assert!(
            !transformed.contains('\n'),
            "transformed should not contain newline"
        );
        // No other control characters should be present
        assert!(
            !transformed.chars().any(|c| c.is_control()),
            "transformed should not contain control characters"
        );
        // Length should not exceed the maximum
        assert!(
            transformed.len() <= 64,
            "transformed length should be <= 64"
        );
    }

    #[test]
    fn sweep_events_untested() {
        use serde_json::json;
        // Case 1: minimal event with all optional fields None
        let e1 = Event {
            at: 0,
            kind: "disk.format",
            disk: "disk1".to_string(),
            size_bytes: 1024,
            mode: None,
            fs: None,
            result: "done",
            code: None,
        };
        let expected_json1 = json!({
            "at": 0,
            "kind": "disk.format",
            "disk": "disk1",
            "size_bytes": 1024,
            "mode": null,
            "fs": null,
            "result": "done",
            "code": null
        });
        assert_eq!(e1.json(), expected_json1);
        let expected_line1 =
            "ALP-EVENT disk.format done disk=\"disk1\" size=1024 mode=- fs=- code=-";
        assert_eq!(e1.line(), expected_line1);
        assert!(e1.line().starts_with("ALP-EVENT"));
        assert!(e1.line().contains("disk=\"disk1\""));
        assert!(e1.line().contains("size=1024"));
        assert!(e1.line().contains("mode=-"));
        assert!(e1.line().contains("fs=-"));
        assert!(e1.line().contains("code=-"));
        assert!(!e1.line().contains("null"));

        // Case 2: all optional fields Some
        let e2 = Event {
            at: 1_234_567_890,
            kind: "disk.check",
            disk: "disk2".to_string(),
            size_bytes: 0,
            mode: Some("quick"),
            fs: Some("ext4"),
            result: "failed",
            code: Some("E-123".to_string()),
        };
        let expected_json2 = json!({
            "at": 1_234_567_890,
            "kind": "disk.check",
            "disk": "disk2",
            "size_bytes": 0,
            "mode": "quick",
            "fs": "ext4",
            "result": "failed",
            "code": "E-123"
        });
        assert_eq!(e2.json(), expected_json2);
        let expected_line2 =
            "ALP-EVENT disk.check failed disk=\"disk2\" size=0 mode=quick fs=ext4 code=E-123";
        assert_eq!(e2.line(), expected_line2);
        assert!(e2.line().contains("mode=quick"));
        assert!(e2.line().contains("fs=ext4"));
        assert!(e2.line().contains("code=E-123"));

        // Case 3: empty disk string
        let e3 = Event {
            at: 1,
            kind: "disk.eject",
            disk: "".to_string(),
            size_bytes: 512,
            mode: None,
            fs: None,
            result: "stopped",
            code: None,
        };
        let expected_json3 = json!({
            "at": 1,
            "kind": "disk.eject",
            "disk": "",
            "size_bytes": 512,
            "mode": null,
            "fs": null,
            "result": "stopped",
            "code": null
        });
        assert_eq!(e3.json(), expected_json3);
        let expected_line3 = "ALP-EVENT disk.eject stopped disk=\"\" size=512 mode=- fs=- code=-";
        assert_eq!(e3.line(), expected_line3);

        // Case 4: disk string containing a double quote
        let e4 = Event {
            at: 2,
            kind: "recovery.replace",
            disk: "disk\"3".to_string(),
            size_bytes: 2048,
            mode: Some("secure"),
            fs: Some("xfs"),
            result: "done",
            code: Some("X".to_string()),
        };
        let expected_json4 = json!({
            "at": 2,
            "kind": "recovery.replace",
            "disk": "disk\"3",
            "size_bytes": 2048,
            "mode": "secure",
            "fs": "xfs",
            "result": "done",
            "code": "X"
        });
        assert_eq!(e4.json(), expected_json4);
        let expected_line4 =
            "ALP-EVENT recovery.replace done disk=\"disk\"3\" size=2048 mode=secure fs=xfs code=X";
        assert_eq!(e4.line(), expected_line4);

        // Additional checks: JSON objects contain all expected keys
        for json_value in &[
            expected_json1,
            expected_json2,
            expected_json3,
            expected_json4,
        ] {
            assert!(json_value.get("at").is_some());
            assert!(json_value.get("kind").is_some());
            assert!(json_value.get("disk").is_some());
            assert!(json_value.get("size_bytes").is_some());
            assert!(json_value.get("mode").is_some());
            assert!(json_value.get("fs").is_some());
            assert!(json_value.get("result").is_some());
            assert!(json_value.get("code").is_some());
        }

        // Ensure the KEEP constant is as expected
        assert_eq!(KEEP, 200);
    }
}
