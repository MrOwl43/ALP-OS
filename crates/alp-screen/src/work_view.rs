// SPDX-License-Identifier: AGPL-3.0-or-later
//! The running work in the status window of Home (ADR 0061, owner
//! 2026-12-22: nothing runs behind the person's back; 2026-12-24: in the
//! status window, not in a panel at the bottom). Pure model, no GTK: the
//! lines come from `state.work`, which holds no names (`alp_live::work`).
//! A line stays a little after its work ended (alpd decides how long).

use serde_json::Value;

use crate::i18n::Texts;
use crate::import_view;

/// How a line looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// A turning wheel.
    Working,
    /// A clock.
    Waiting,
    Done,
    /// It ended early: asked to, or something went wrong.
    Stopped,
    Failed,
}

/// One line of running work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// alpd's name for the kind of work.
    pub kind: String,
    pub text: String,
    /// Time left, what it waits for, or how it ended.
    pub note: Option<String>,
    pub percent: Option<u8>,
    pub look: Look,
}

impl Row {
    /// The whole line for a screen reader.
    pub fn spoken(&self) -> String {
        let mut s = self.text.clone();
        if let Some(p) = self.percent {
            s += &format!(", {p}%");
        }
        if let Some(n) = &self.note {
            s += &format!(", {n}");
        }
        s
    }
}

fn row(w: &Value, t: &Texts) -> Option<Row> {
    let kind = w["kind"].as_str()?.to_string();
    let text = t
        .get(&format!("work.{kind}"))
        .unwrap_or_else(|| t.t("work.other"));
    let say = |k: &str| Some(t.t(k));
    let (look, note) = match w["state"].as_str()? {
        "waiting" => (
            Look::Waiting,
            w["waits_for"]
                .as_str()
                .and_then(|x| t.get(&format!("work.wait.{x}"))),
        ),
        "paused" => (Look::Waiting, say("work.state.paused")),
        "stopping" => (Look::Working, say("work.state.stopping")),
        "done" => (Look::Done, say("work.state.done")),
        "stopped" => (Look::Stopped, say("work.state.stopped")),
        "failed" => (Look::Failed, say("work.state.failed")),
        _ => (
            Look::Working,
            import_view::left(t, w["seconds_left"].as_u64()),
        ),
    };
    let percent = w["percent"].as_u64().map(|p| p.min(100) as u8);
    Some(Row {
        kind,
        text,
        note,
        percent,
        look,
    })
}

/// The switch in Settings > Display (`prefs.work_panel`).
pub fn on(w: &Value) -> bool {
    w["prefs"]["work_panel"].as_bool().unwrap_or(false)
}

/// What runs now, for the status window; empty when nothing runs, the
/// archive is locked or the switch is off.
pub fn rows(w: &Value, t: &Texts) -> Vec<Row> {
    if !on(w) {
        return Vec::new();
    }
    w["work"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| row(w, t))
        .collect()
}

/// Every text key of the lines themselves (checked against en.json; the kinds
/// and waits are checked in `alp_live::work`).
pub const KEYS: &[&str] = &[
    "work.title",
    "work.other",
    "work.state.paused",
    "work.state.stopping",
    "work.state.done",
    "work.state.stopped",
    "work.state.failed",
    "work.set",
    "work.set.d",
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn texts() -> Texts {
        Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap()
    }

    fn state(on: bool, work: &[(&str, &str)]) -> Value {
        let work: Vec<Value> = work
            .iter()
            .map(|(k, s)| json!({"kind": k, "state": s, "waits_for": null, "percent": null, "seconds_left": null}))
            .collect();
        json!({"prefs": {"work_panel": on}, "work": work})
    }

    #[test]
    fn lines_only_with_work_and_only_when_on() {
        let t = texts();
        let one = [("import", "running")];
        assert!(rows(&state(true, &[]), &t).is_empty());
        assert_eq!(rows(&state(true, &one), &t)[0].kind, "import");
        assert!(rows(&state(false, &one), &t).is_empty());
        // Locked, or an alpd that does not know the list.
        let locked = json!({"prefs": {"work_panel": true}, "work": null});
        assert!(on(&locked) && rows(&locked, &t).is_empty());
        assert!(!on(&json!({})) && rows(&json!({}), &t).is_empty());
    }

    #[test]
    fn lines_say_what_and_how_it_stands() {
        let t = texts();
        let w = json!({"prefs": {"work_panel": true}, "work": [
            {"kind": "backup_disk", "state": "running", "percent": 41, "seconds_left": 70_000},
            {"kind": "damage_check", "state": "waiting", "waits_for": "quiet", "percent": 12},
            {"kind": "made_later", "state": "failed", "percent": null}]});
        let rows = rows(&w, &t);
        assert_eq!(
            rows[0].spoken(),
            "Copying your archive to the backup disk, 41%, About 20 hours left"
        );
        assert_eq!(rows[0].look, Look::Working);
        assert_eq!(
            rows[1].note.as_deref(),
            Some("Goes on when the computer is not in use")
        );
        assert_eq!((rows[1].look, rows[1].percent), (Look::Waiting, Some(12)));
        // A kind this screen has no words for still shows.
        assert_eq!(rows[2].text, "Working in the background");
        assert_eq!(rows[2].look, Look::Failed);
    }

    #[test]
    fn every_line_shows_and_every_key_exists() {
        let t = texts();
        let five: Vec<(&str, &str)> = ["import", "export", "update", "faces", "gallery_care"]
            .iter()
            .map(|k| (*k, "running"))
            .collect();
        assert_eq!(rows(&state(true, &five), &t).len(), 5);
        for k in KEYS {
            assert!(t.get(k).is_some(), "{k}");
        }
    }
}
