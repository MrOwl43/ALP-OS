// SPDX-License-Identifier: AGPL-3.0-or-later
//! The graphics card's side of the model server (ADR 0060): what it tells
//! alpd, how a check of the card is judged, and the watch on a card that
//! stops answering. Pure; the model runs are in `engine` and `cardcheck`.

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Where the server says what looks at the photos. In its own runtime
/// directory, kept over a restart of the server, gone after a restart of
/// the computer.
pub const STATUS_PATH: &str = "/run/alp-ml/card";

/// Where [`Check`] is written by `alp-ml card-check`.
pub const CHECK_PATH: &str = "/run/alp-ml/card-check.json";

/// One photo takes a card well under a second; a run this long means the
/// card or its driver hangs, and nothing in this process can end it.
pub const STUCK: Duration = Duration::from_secs(180);

/// The card's numbers must point the same way as the processor's for the
/// same file. Half precision against full measured 0.99997 (ADR 0060).
pub const SAME: f32 = 0.999;

/// What looks at the photos now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Card,
    /// The card was given up; the technical reason, for the log only.
    Processor(String),
}

impl Status {
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut l = text.lines();
        match l.next()? {
            "card" => Some(Status::Card),
            "processor" => Some(Status::Processor(l.next().unwrap_or("").to_string())),
            _ => None,
        }
    }

    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Status::Card => "card\n".into(),
            Status::Processor(why) => {
                let why: String = why
                    .chars()
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .take(400)
                    .collect();
                format!("processor\n{why}\n")
            }
        }
    }

    /// Writes it unless the file says so already. Never fails: the photos
    /// matter more than the line about them.
    pub fn write(&self, path: &Path) {
        let t = self.text();
        if std::fs::read_to_string(path).is_ok_and(|old| old == t) {
            return;
        }
        // Whole or not at all: alpd may read it now.
        let new = path.with_extension("new");
        if let Err(e) = std::fs::write(&new, t).and_then(|()| std::fs::rename(&new, path)) {
            eprintln!("alp-ml: {}: {e}", path.display());
        }
    }
}

/// What a check of the card found (`alp-ml card-check`), as JSON for alpd.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    /// Use the card.
    pub ok: bool,
    /// Why not: "no_card", "wrong", "slower" or "failed".
    #[serde(default)]
    pub reason: Option<String>,
    /// Technical words for the log.
    #[serde(default)]
    pub detail: Option<String>,
    /// How alike the card's and the processor's answers are (1: the same).
    #[serde(default)]
    pub same: Option<f32>,
    /// One picture on the card, and with the processor's own model.
    #[serde(default)]
    pub card_ms: Option<u64>,
    #[serde(default)]
    pub processor_ms: Option<u64>,
}

impl Check {
    #[must_use]
    pub fn failed(reason: &str, detail: impl Into<String>) -> Self {
        Self {
            ok: false,
            reason: Some(reason.into()),
            detail: Some(detail.into()),
            same: None,
            card_ms: None,
            processor_ms: None,
        }
    }

    /// Right numbers first, then speed: a card that is wrong or no faster
    /// than the processor is not used.
    #[must_use]
    pub fn judge(same: f32, card: Duration, processor: Duration) -> Self {
        let ms = |d: Duration| u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
        // NaN is not at least anything, so it counts as wrong.
        let right = same >= SAME;
        let reason = if !right {
            Some("wrong")
        } else if card >= processor {
            Some("slower")
        } else {
            None
        };
        Self {
            ok: reason.is_none(),
            reason: reason.map(Into::into),
            detail: None,
            same: same.is_finite().then_some(same),
            card_ms: Some(ms(card)),
            processor_ms: Some(ms(processor)),
        }
    }
}

/// Since when the card has been at work on one picture.
#[derive(Debug, Clone, Default)]
pub struct Watch(Arc<Mutex<Option<Instant>>>);

/// Ends the work when dropped, also after an error or a panic.
pub struct AtWork(Watch);

impl Watch {
    #[must_use]
    pub fn begin(&self) -> AtWork {
        self.set(Some(Instant::now()));
        AtWork(self.clone())
    }

    fn set(&self, v: Option<Instant>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = v;
    }

    /// The card has been at one picture for longer than `limit`.
    #[must_use]
    pub fn stuck(&self, limit: Duration) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some_and(|t| t.elapsed() >= limit)
    }
}

impl Drop for AtWork {
    fn drop(&mut self) {
        self.0.set(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_reads_back_and_stays_two_lines() {
        for s in [Status::Card, Status::Processor("lost the device".into())] {
            assert_eq!(Status::parse(&s.text()), Some(s));
        }
        let s = Status::Processor("a\nb\u{1b}[2J".into()).text();
        assert_eq!(s.lines().count(), 2, "{s:?}");
        assert!(!s.contains('\u{1b}'));
        assert_eq!(Status::parse(""), None);
        assert_eq!(Status::parse("cards\n"), None);
        assert_eq!(
            Status::parse("processor\n"),
            Some(Status::Processor(String::new()))
        );
    }

    #[test]
    fn a_wrong_or_slow_card_is_not_used() {
        let ms = Duration::from_millis;
        assert!(Check::judge(0.9999, ms(40), ms(900)).ok);
        let c = Check::judge(0.9, ms(40), ms(900));
        assert_eq!((c.ok, c.reason.as_deref()), (false, Some("wrong")));
        let c = Check::judge(f32::NAN, ms(40), ms(900));
        assert_eq!(
            (c.ok, c.reason.as_deref(), c.same),
            (false, Some("wrong"), None)
        );
        let c = Check::judge(1.0, ms(900), ms(900));
        assert_eq!((c.ok, c.reason.as_deref()), (false, Some("slower")));
    }

    #[test]
    fn check_reads_and_writes() {
        let c = Check::judge(1.0, Duration::from_millis(5), Duration::from_millis(50));
        let t = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<Check>(&t).unwrap(), c);
        let c: Check = serde_json::from_str(r#"{"ok":false,"reason":"no_card"}"#).unwrap();
        assert_eq!(c.card_ms, None);
    }

    #[test]
    fn the_watch_ends_with_the_work() {
        let w = Watch::default();
        assert!(!w.stuck(Duration::ZERO));
        let at = w.begin();
        assert!(w.stuck(Duration::ZERO));
        assert!(!w.stuck(STUCK));
        drop(at);
        assert!(!w.stuck(Duration::ZERO));
        let w2 = w.clone();
        let _ = std::panic::catch_unwind(move || {
            let _at = w2.begin();
            panic!("driver");
        });
        assert!(!w.stuck(Duration::ZERO));
    }
}
