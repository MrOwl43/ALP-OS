// SPDX-License-Identifier: AGPL-3.0-or-later
//! The panel of running work at the bottom of Home (ADR 0061, owner
//! 2026-12-22: nothing runs behind the person's back). Pure model, no GTK:
//! the lines come from `state.work`, which holds no names (`alp_live::work`).
//!
//! - No work, no panel. A line stays a little after its work ended (alpd
//!   decides how long).
//! - "Hide" hides the panel, never the work, and says so. What ran at that
//!   moment does not bring it back, also when it starts again later; any
//!   other kind of work does.
//! - `prefs.work_panel` turns it off for good.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::i18n::Texts;
use crate::import_view;

/// So many lines show before "Show n more", where Home has the room.
pub const LINES: usize = 3;
/// The words after "Hide" stay this long.
pub const SAID_SECS: u64 = 10;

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

/// One line of the panel.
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

/// What the bottom of Home shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Show {
    Nothing,
    /// `more`: how many lines the button would add; `all`: it added them.
    Lines {
        rows: Vec<Row>,
        more: usize,
        all: bool,
    },
    /// Just hidden: says that the work goes on, with "Show again".
    Hidden,
}

/// How many lines, and whether the heading, fit in `room` (what Home leaves
/// free) before Home would have to scroll. One line always shows. `frame`:
/// the panel without lines; `line`: one line; both in the unit of `room`.
pub fn fit(room: i32, frame: i32, line: i32) -> (usize, bool) {
    let lines = (room - frame) / line.max(1);
    // The heading takes about one line.
    let n = usize::try_from(lines).unwrap_or(0);
    (n.clamp(1, LINES), n > LINES)
}

/// The panel between two answers of alpd.
#[derive(Debug, Default)]
pub struct Panel {
    /// Fewer than [`LINES`] on a small screen; 0: not said yet.
    lines: usize,
    /// The switch in Settings.
    on: bool,
    hidden: bool,
    /// When it was hidden, while that is still said.
    said: Option<u64>,
    /// The kinds that were on the panel when it was hidden.
    known: BTreeSet<String>,
    all: bool,
    rows: Vec<Row>,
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

impl Panel {
    /// So many lines fit ([`fit`]).
    pub fn set_lines(&mut self, n: usize) {
        self.lines = n.clamp(1, LINES);
    }

    /// A new answer of alpd at `now` (seconds).
    pub fn update(&mut self, w: &Value, t: &Texts, now: u64) -> Show {
        self.on = w["prefs"]["work_panel"].as_bool().unwrap_or(false);
        self.rows = w["work"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|w| row(w, t))
            .collect();
        if self.hidden
            && self.rows.iter().any(|r| {
                matches!(r.look, Look::Working | Look::Waiting) && !self.known.contains(&r.kind)
            })
        {
            self.show_again();
        }
        if self
            .said
            .is_some_and(|at| now.saturating_sub(at) >= SAID_SECS)
        {
            self.said = None;
        }
        self.show()
    }

    /// The person pressed Hide.
    pub fn hide(&mut self, now: u64) -> Show {
        self.hidden = true;
        self.said = Some(now);
        self.all = false;
        self.known.extend(self.rows.iter().map(|r| r.kind.clone()));
        self.show()
    }

    /// "Show again", or the switch in Settings turned on.
    pub fn show_again(&mut self) -> Show {
        self.hidden = false;
        self.said = None;
        self.show()
    }

    /// "Show n more" and "Show fewer".
    pub fn toggle_all(&mut self) -> Show {
        self.all = !self.all;
        self.show()
    }

    /// Turned on, but hidden for now (Settings says so).
    pub fn hidden_for_now(&self) -> bool {
        self.on && self.hidden
    }

    /// The switch in Settings.
    pub fn switch(&self) -> bool {
        self.on && !self.hidden
    }

    fn show(&self) -> Show {
        if !self.on || self.rows.is_empty() {
            Show::Nothing
        } else if self.hidden {
            if self.said.is_some() {
                Show::Hidden
            } else {
                Show::Nothing
            }
        } else {
            let lines = if self.lines == 0 { LINES } else { self.lines };
            let more = self.rows.len().saturating_sub(lines);
            let n = if self.all { self.rows.len() } else { lines };
            Show::Lines {
                rows: self.rows.iter().take(n).cloned().collect(),
                more,
                all: self.all && more > 0,
            }
        }
    }
}

/// Every text key of the panel itself (checked against en.json; the kinds
/// and waits are checked in `alp_live::work`).
pub const KEYS: &[&str] = &[
    "work.title",
    "work.hide",
    "work.hide.d",
    "work.hidden",
    "work.show",
    "work.more",
    "work.less",
    "work.other",
    "work.state.paused",
    "work.state.stopping",
    "work.state.done",
    "work.state.stopped",
    "work.state.failed",
    "work.set",
    "work.set.d",
    "work.set.hidden",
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

    fn kinds(s: &Show) -> Vec<String> {
        match s {
            Show::Lines { rows, .. } => rows.iter().map(|r| r.kind.clone()).collect(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn it_is_there_only_with_work_and_only_when_on() {
        let t = texts();
        let mut p = Panel::default();
        assert_eq!(p.update(&state(true, &[]), &t, 0), Show::Nothing);
        let one = [("import", "running")];
        assert_eq!(kinds(&p.update(&state(true, &one), &t, 0)), ["import"]);
        assert_eq!(p.update(&state(false, &one), &t, 0), Show::Nothing);
        // Locked, or an alpd that does not know the list.
        assert_eq!(
            p.update(&json!({"prefs": {"work_panel": true}, "work": null}), &t, 0),
            Show::Nothing
        );
        assert_eq!(p.update(&json!({}), &t, 0), Show::Nothing);
    }

    #[test]
    fn lines_say_what_and_how_it_stands() {
        let t = texts();
        let mut p = Panel::default();
        let w = json!({"prefs": {"work_panel": true}, "work": [
            {"kind": "backup_disk", "state": "running", "percent": 41, "seconds_left": 70_000},
            {"kind": "damage_check", "state": "waiting", "waits_for": "quiet", "percent": 12},
            {"kind": "made_later", "state": "failed", "percent": null}]});
        let Show::Lines { rows, more, all } = p.update(&w, &t, 0) else {
            panic!()
        };
        assert_eq!((more, all), (0, false));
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
    fn hiding_says_so_and_only_other_work_brings_it_back() {
        let t = texts();
        let mut p = Panel::default();
        let first = state(true, &[("import", "running"), ("faces", "running")]);
        p.update(&first, &t, 100);
        assert_eq!(p.hide(100), Show::Hidden);
        assert!(p.hidden_for_now() && !p.switch());
        assert_eq!(p.update(&first, &t, 109), Show::Hidden);
        assert_eq!(p.update(&first, &t, 110), Show::Nothing);
        // One ends, the other starts again later: still hidden.
        p.update(&state(true, &[("import", "done")]), &t, 200);
        let again = state(true, &[("faces", "running")]);
        assert_eq!(p.update(&again, &t, 900), Show::Nothing);
        // Something that has ended does not bring it back either.
        let ended = state(true, &[("update", "done")]);
        assert_eq!(p.update(&ended, &t, 901), Show::Nothing);
        let new = state(true, &[("backup_disk", "waiting"), ("faces", "running")]);
        assert_eq!(kinds(&p.update(&new, &t, 902)), ["backup_disk", "faces"]);
        assert!(p.switch() && !p.hidden_for_now());
    }

    #[test]
    fn show_again_and_the_switch_bring_it_back() {
        let t = texts();
        let mut p = Panel::default();
        let w = state(true, &[("import", "running")]);
        p.update(&w, &t, 0);
        p.hide(0);
        assert_eq!(kinds(&p.show_again()), ["import"]);
        assert_eq!(kinds(&p.update(&w, &t, 2)), ["import"]);
        // Locked and signed in again: hidden stays hidden.
        p.hide(3);
        p.update(
            &json!({"prefs": {"work_panel": true}, "work": null}),
            &t,
            60,
        );
        assert_eq!(p.update(&w, &t, 90), Show::Nothing);
    }

    #[test]
    fn a_small_screen_gets_fewer_lines() {
        // Frame 36, line 28.
        let f = |room| fit(room, 36, 28);
        assert_eq!(f(400), (3, true));
        assert_eq!(f(148), (3, true));
        assert_eq!(f(147), (3, false));
        assert_eq!(f(100), (2, false));
        assert_eq!(f(0), (1, false));
        assert_eq!(f(-300), (1, false));
        let t = texts();
        let mut p = Panel::default();
        p.set_lines(1);
        let w = state(true, &[("import", "running"), ("faces", "running")]);
        let s = p.update(&w, &t, 0);
        assert!(matches!(s, Show::Lines { more: 1, rows, .. } if rows.len() == 1));
    }

    #[test]
    fn many_lines_stay_short_until_asked() {
        let t = texts();
        let mut p = Panel::default();
        let five: Vec<(&str, &str)> = ["import", "export", "update", "faces", "gallery_care"]
            .iter()
            .map(|k| (*k, "running"))
            .collect();
        let s = p.update(&state(true, &five), &t, 0);
        assert!(matches!(&s, Show::Lines { more: 2, all: false, rows } if rows.len() == 3));
        assert!(
            matches!(p.toggle_all(), Show::Lines { more: 2, all: true, rows } if rows.len() == 5)
        );
        // Fewer again: no button that does nothing.
        let s = p.update(&state(true, &five[..2]), &t, 2);
        assert!(matches!(
            s,
            Show::Lines {
                more: 0,
                all: false,
                ..
            }
        ));
        for k in KEYS {
            assert!(t.get(k).is_some(), "{k}");
        }
    }
}
