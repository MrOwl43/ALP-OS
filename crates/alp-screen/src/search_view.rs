// SPDX-License-Identifier: AGPL-3.0-or-later
//! What Advanced > Phones and gallery > Smart search shows (ADR 0056),
//! from alpd's `ml/status`. Pure, so it is tested without a screen.
//!
//! `ml/status` answers `{"available": bool, "model": "small"|"medium",
//! "on": bool, "phase": "off"|"waiting"|"starting"|"indexing"|"ready"|
//! "failed", "wait": text key, "done": n, "total": n}`.

use serde_json::Value;

/// alpd's paths for the switch.
pub const STATUS: &str = "live/ml/status";
pub const ON: &str = "live/ml/on";
pub const OFF: &str = "live/ml/off";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Off,
    Waiting,
    Starting,
    Indexing,
    Ready,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub available: bool,
    pub medium: bool,
    pub on: bool,
    pub phase: Phase,
    pub wait: Option<String>,
    pub done: Option<u64>,
    pub total: Option<u64>,
}

/// Reads `ml/status`. Anything it cannot read counts as not available, so
/// the screen shows no switch rather than a wrong one.
#[must_use]
pub fn parse(v: &Value) -> Status {
    let phase = match v.get("phase").and_then(Value::as_str) {
        Some("waiting") => Phase::Waiting,
        Some("starting") => Phase::Starting,
        Some("indexing") => Phase::Indexing,
        Some("ready") => Phase::Ready,
        Some("failed") => Phase::Failed,
        _ => Phase::Off,
    };
    let on = v.get("on").and_then(Value::as_bool).unwrap_or(false);
    // A text key from alpd: letters, digits, dots and dashes only.
    let wait = v
        .get("wait")
        .and_then(Value::as_str)
        .filter(|k| {
            !k.is_empty()
                && k.len() <= 64
                && k.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
        })
        .map(str::to_string);
    Status {
        available: v.get("available").and_then(Value::as_bool).unwrap_or(false),
        medium: v.get("model").and_then(Value::as_str) == Some("medium"),
        on,
        phase: if on { phase } else { Phase::Off },
        wait,
        done: v.get("done").and_then(Value::as_u64),
        total: v.get("total").and_then(Value::as_u64),
    }
}

/// The line under the switch: a text key and the values to fill in.
#[must_use]
pub fn line(s: &Status) -> (String, Vec<(&'static str, String)>) {
    match s.phase {
        Phase::Off => ("search3.off".into(), vec![]),
        Phase::Waiting => (
            s.wait.clone().unwrap_or_else(|| "search3.wait".into()),
            vec![],
        ),
        Phase::Starting => ("search3.starting".into(), vec![]),
        Phase::Indexing => match (s.done, s.total) {
            (Some(d), Some(t)) if t > 0 => (
                "search3.indexing.n".into(),
                vec![("done", d.min(t).to_string()), ("total", t.to_string())],
            ),
            _ => ("search3.indexing".into(), vec![]),
        },
        Phase::Ready => ("search3.ready".into(), vec![]),
        Phase::Failed => ("search3.failed".into(), vec![]),
    }
}

/// The help text for the (?) beside the switch.
#[must_use]
pub fn help_key(s: &Status) -> &'static str {
    if s.medium {
        "search3.help.medium"
    } else {
        "search3.help.small"
    }
}

/// Every text key the switch can use (the gate's own keys come from alpd).
pub const KEYS: &[&str] = &[
    "search3.switch",
    "search3.off",
    "search3.wait",
    "search3.starting",
    "search3.indexing",
    "search3.indexing.n",
    "search3.ready",
    "search3.failed",
    "search3.help.small",
    "search3.help.medium",
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// alpd serves these under /api/v1/live/; without the prefix the screen
    /// got "Not found" (owner's test of 0.3).
    #[test]
    fn the_calls_go_to_alpds_live_api() {
        for p in [STATUS, ON, OFF] {
            assert!(p.starts_with("live/ml/"), "{p}");
        }
    }

    #[test]
    fn reads_alpd_status() {
        let s = parse(&json!({"available": true, "model": "medium", "on": true,
                              "phase": "indexing", "done": 12, "total": 340}));
        assert!(s.available && s.medium && s.on);
        assert_eq!(s.phase, Phase::Indexing);
        let (k, v) = line(&s);
        assert_eq!(k, "search3.indexing.n");
        assert_eq!(v, vec![("done", "12".into()), ("total", "340".into())]);
        assert_eq!(help_key(&s), "search3.help.medium");
    }

    #[test]
    fn broken_answers_show_no_switch() {
        for v in [
            json!(null),
            json!({}),
            json!({"available": "yes"}),
            json!([]),
        ] {
            assert!(!parse(&v).available, "{v}");
        }
    }

    #[test]
    fn off_wins_over_a_stale_phase() {
        let s = parse(&json!({"available": true, "on": false, "phase": "ready"}));
        assert_eq!(line(&s).0, "search3.off");
    }

    #[test]
    fn waiting_shows_the_gate_line_or_a_plain_one() {
        let s = parse(
            &json!({"available": true, "on": true, "phase": "waiting", "wait": "gpu3.wait.driver"}),
        );
        assert_eq!(line(&s).0, "gpu3.wait.driver");
        let bad =
            parse(&json!({"available": true, "on": true, "phase": "waiting", "wait": "<b>x</b>"}));
        assert_eq!(line(&bad).0, "search3.wait");
    }

    #[test]
    fn counts_never_go_past_the_total() {
        let s = parse(
            &json!({"available": true, "on": true, "phase": "indexing", "done": 9, "total": 5}),
        );
        assert_eq!(line(&s).1[0].1, "5");
        let none = parse(&json!({"available": true, "on": true, "phase": "indexing", "total": 0}));
        assert_eq!(line(&none).0, "search3.indexing");
    }

    #[test]
    fn every_key_is_in_the_english_texts() {
        let en: Value =
            serde_json::from_str(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        for k in KEYS {
            assert!(
                en.get(*k).and_then(Value::as_str).is_some(),
                "{k} missing from en.json"
            );
        }
        assert!(
            en["search3.indexing.n"]
                .as_str()
                .unwrap()
                .contains("{done}")
        );
    }
}
