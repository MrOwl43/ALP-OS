// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the screen says about smart search (ADR 0056, ADR 0094, demo 0.45):
//! the block in Settings > Gallery and the entry in Home's status window,
//! both from the same answer of alpd (`ml/status`, `state.search`). Pure,
//! so it is tested without a screen.
//!
//! The answer is alp-ml's `switch::Status`. Every number on the screen was
//! counted; what is not known is left out, never guessed.

use serde_json::Value;

use crate::card_view::{self, Card};
use crate::home_view::Line;
use crate::model::home::number;

/// alpd's paths for the switch and the scan.
pub const STATUS: &str = "live/ml/status";
pub const ON: &str = "live/ml/on";
pub const OFF: &str = "live/ml/off";
pub const STOP: &str = "live/ml/scan/stop";
pub const START: &str = "live/ml/scan/start";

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
    /// With `Waiting`: for what, alpd's text key.
    pub wait: Option<String>,
    /// How many photos can be searched, and how many there are.
    pub count: Option<(u64, u64)>,
    /// Photos that were tried and could not be looked at.
    pub missing: Option<u64>,
    pub stopped: bool,
    pub per_hour: Option<u64>,
    /// How long ago a photo was last looked at, in seconds.
    pub last: Option<u64>,
    /// The hot part ("processor", "card") and its degrees Celsius.
    pub hot: Option<(String, i64)>,
    /// With `Failed`: tried again in so many seconds.
    pub again: Option<u64>,
    /// With `Failed`: it ended again and again.
    pub ended: bool,
}

/// Reads alpd's answer. Anything it cannot read counts as not available, so
/// the screen shows no switch rather than a wrong one.
#[must_use]
pub fn parse(v: &Value) -> Status {
    let phase = match v["phase"].as_str() {
        Some("waiting") => Phase::Waiting,
        Some("starting") => Phase::Starting,
        Some("indexing") => Phase::Indexing,
        Some("ready") => Phase::Ready,
        Some("failed") => Phase::Failed,
        _ => Phase::Off,
    };
    let yes = |k: &str| v[k].as_bool().unwrap_or(false);
    let n = |k: &str| v[k].as_u64();
    let on = yes("on");
    Status {
        available: yes("available"),
        medium: v["model"].as_str() == Some("medium"),
        on,
        phase: if on { phase } else { Phase::Off },
        wait: v["wait"].as_str().map(str::to_string),
        count: n("total")
            .zip(n("done"))
            .map(|(total, done)| (done.min(total), total)),
        missing: n("missing"),
        stopped: yes("stopped"),
        per_hour: n("per_hour").filter(|n| *n > 0),
        last: n("last_secs"),
        hot: v["hot"][0]
            .as_str()
            .zip(v["hot"][1].as_i64())
            .map(|(part, c)| (part.to_string(), c)),
        again: n("again_secs"),
        ended: yes("ended"),
    }
}

/// How a headline or a value is coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Ok,
    Warn,
    Bad,
}

/// The colour of the bar: going on, standing still, done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bar {
    Goes,
    Stands,
    Done,
}

/// The button beside the headline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Stop,
    Start,
    /// Looks once more for photos that were left out.
    Again,
    Retry,
}

impl Press {
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Press::Stop => "search4.stop.do",
            Press::Start => "search4.start.do",
            Press::Again => "search4.again.do",
            Press::Retry => "search4.retry.do",
        }
    }

    #[must_use]
    pub fn path(self) -> &'static str {
        if self == Press::Stop { STOP } else { START }
    }

    /// The button is the blue one.
    #[must_use]
    pub fn main(self) -> bool {
        matches!(self, Press::Start | Press::Retry)
    }
}

/// What the screen says, in Settings and on Home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub head: Line,
    pub tone: Tone,
    /// Sentences, one after the other.
    pub say: Vec<Line>,
    /// "4,812 of 12,640 photos", while it is on and counted.
    pub count: Option<(u64, u64)>,
    pub bar: Bar,
    pub press: Option<Press>,
    /// When every photo was done, "14:12": Home's "Scan finished".
    pub finished: Option<String>,
}

/// The wall clock at so many seconds from now (before, when negative): the
/// date when that is another day, and "HH:MM".
pub type Clock<'a> = &'a dyn Fn(i64) -> (Option<String>, String);

fn ago(secs: u64) -> i64 {
    -i64::try_from(secs).unwrap_or(i64::MAX)
}

/// "About 13 hours left.": only while the speed is known.
fn left(s: &Status) -> Option<Line> {
    let (done, total) = s.count?;
    let hours = (total - done).div_ceil(s.per_hour?).max(1);
    Some(match hours {
        1 => Line::key("search4.left.hour"),
        2..=47 => Line::with("search4.left.hours", &[("n", number(hours))]),
        // Rounded to the nearest day.
        _ => Line::with("search4.left.days", &[("n", number((hours + 12) / 24))]),
    })
}

/// What a wait of alpd says. Its keys are its own; one that is not known
/// here gets the plain line.
fn wait(s: &Status, card: Option<&Card>) -> (Line, Tone, Line) {
    let for_card = |tone, key| (Line::key("search4.card"), tone, Line::key(key));
    // AMD: the driver is there already.
    let own = card.is_some_and(|c| !c.driver);
    match s.wait.as_deref() {
        Some("card3.wait.offer") if own => for_card(Tone::Warn, "card3.wait.offer.amd"),
        Some("card3.wait.offer") => for_card(Tone::Warn, "card3.wait.offer"),
        Some("card3.wait.installing") if own => for_card(Tone::Plain, "card3.wait.installing.amd"),
        Some("card3.wait.installing") => for_card(Tone::Plain, "card3.wait.installing"),
        Some("card3.wait.refit") => for_card(Tone::Plain, "card3.wait.refit"),
        Some("card3.wait.restart") => for_card(Tone::Warn, "card3.wait.restart"),
        Some("card3.wait.check") => for_card(Tone::Plain, "card3.wait.check"),
        Some("card3.wait.failed") => for_card(Tone::Warn, "card3.wait.failed"),
        other => (
            Line::key("search4.start"),
            Tone::Plain,
            Line::key(if other == Some("search3.wait.photos") {
                "search3.wait.photos"
            } else {
                "search3.wait"
            }),
        ),
    }
}

#[must_use]
pub fn view(s: &Status, card: Option<&Card>, clock: Clock) -> View {
    let key = Line::key;
    let mut v = View {
        head: key("search4.off"),
        tone: Tone::Plain,
        say: vec![key("search4.off.d")],
        count: s.count.filter(|_| s.phase != Phase::Off),
        bar: Bar::Goes,
        press: None,
        finished: None,
    };
    let stands = |v: &mut View| {
        v.head = key("search4.stop");
        v.tone = Tone::Warn;
        v.say = vec![key("search4.stop.d")];
        v.bar = Bar::Stands;
        v.press = Some(Press::Start);
    };
    match s.phase {
        Phase::Off => {}
        Phase::Waiting => {
            let (head, tone, say) = wait(s, card);
            (v.head, v.tone, v.say) = (head, tone, vec![say]);
        }
        Phase::Failed => {
            v.head = key("search4.fail");
            v.tone = Tone::Bad;
            v.say = vec![key(if s.ended {
                "search4.fail.ended"
            } else {
                "search4.fail.d"
            })];
            if let Some(secs) = s.again {
                let (day, at) = clock(i64::try_from(secs).unwrap_or(0));
                let at = day.map_or(at.clone(), |d| format!("{at}, {d}"));
                v.say
                    .push(Line::with("search4.fail.again", &[("time", at)]));
            }
            v.bar = Bar::Stands;
            v.press = Some(Press::Retry);
        }
        _ if s.stopped => stands(&mut v),
        Phase::Starting => {
            v.head = key("search4.start");
            // After a restart most photos are searchable already.
            v.say = vec![key(if s.count.is_some_and(|(done, _)| done > 0) {
                "search4.start.now"
            } else {
                "search4.start.d"
            })];
            v.press = Some(Press::Stop);
        }
        Phase::Indexing => {
            v.press = Some(Press::Stop);
            let left = left(s);
            if s.hot.is_some() {
                v.head = key("search4.hot");
                v.tone = Tone::Warn;
                v.say = vec![key("search4.hot.d")];
                v.say.extend(left);
            } else {
                v.head = key("search4.scan");
                v.say = left.into_iter().collect();
                v.say.push(key("search4.scan.d"));
            }
        }
        Phase::Ready => {
            // "Every photo" only when that was counted.
            let all = s.count.is_some_and(|(done, total)| done == total);
            if all {
                v.head = key("search4.ready");
                v.tone = Tone::Ok;
            } else {
                v.head = key("search4.home.done");
            }
            v.say = vec![key("search4.ready.d")];
            v.bar = Bar::Done;
            v.press = Some(Press::Again);
            // Only today's: an old one is no news.
            v.finished = s
                .last
                .filter(|_| all)
                .map(|secs| clock(ago(secs)))
                .and_then(|(day, at)| day.is_none().then_some(at));
        }
    }
    v
}

/// One line of "Details": its name, its value, and whether that is a
/// warning.
pub type Detail = (&'static str, Line, bool);

/// The lines of "Details" in Settings, while smart search is on. A line
/// whose value is not known is not there.
#[must_use]
pub fn details(s: &Status, card: Option<&Card>, clock: Clock) -> Vec<Detail> {
    let mut out: Vec<Detail> = Vec::new();
    let n = |n: u64| Line::words(number(n));
    if let Some((done, total)) = s.count {
        let of = Line::with(
            "search4.d.of",
            &[("done", number(done)), ("total", number(total))],
        );
        out.push(("search4.d.done", of, false));
        // Which photos cannot be read shows only at the end.
        let known = s.phase == Phase::Ready && !s.stopped;
        let missing = s.missing.unwrap_or(0);
        let open = (total - done).saturating_sub(missing);
        out.push(("search4.d.left", n(open), false));
        if known {
            out.push(("search4.d.missing", n(missing), false));
        }
    }
    let runs = s.phase == Phase::Indexing;
    match s.per_hour.filter(|_| runs) {
        Some(p) => out.push((
            "search4.d.speed",
            Line::with("search4.d.speed.n", &[("n", number(p))]),
            false,
        )),
        // Runs, but the speed is not known yet.
        None if runs => {}
        None => out.push(("search4.d.speed", Line::key("search4.d.speed.none"), false)),
    }
    out.push(match &s.hot {
        Some((part, c)) => (
            "search4.d.slow",
            Line::with(
                if part == "card" {
                    "search4.d.slow.card"
                } else {
                    "search4.d.slow.processor"
                },
                &[("n", c.to_string())],
            ),
            true,
        ),
        None => ("search4.d.slow", Line::key("search4.d.slow.none"), false),
    });
    let last = match s.last {
        Some(0..=59) => Some(Line::key("search4.d.last.now")),
        Some(secs) => {
            let (day, at) = clock(ago(secs));
            Some(match day {
                None => Line::with("search4.d.last.today", &[("time", at)]),
                Some(d) => Line::words(format!("{d}, {at}")),
            })
        }
        None if s.count.is_some_and(|(done, _)| done == 0) => {
            Some(Line::key("search4.d.last.none"))
        }
        None => None,
    };
    out.extend(last.map(|l| ("search4.d.last", l, false)));
    out.push((
        "search4.d.on",
        Line::key(if card.is_some_and(|c| c.phase == "ready") {
            "search4.d.on.card"
        } else {
            "search4.d.on.processor"
        }),
        false,
    ));
    out
}

/// "4,812 of 12,640 photos", for Home; with a full stop for Settings.
#[must_use]
pub fn count_line((done, total): (u64, u64), stop: bool) -> Line {
    Line::with(
        if stop {
            "search4.count.stop"
        } else {
            "search4.count"
        },
        &[("done", number(done)), ("total", number(total))],
    )
}

/// How full the bar is; full only when all are done.
#[must_use]
pub fn fraction(count: Option<(u64, u64)>) -> f64 {
    match count {
        Some((done, total)) if total > 0 => done as f64 / total as f64,
        _ => 0.0,
    }
}

/// `state.search` and `state.gpu`, for Home's entry; `None`: nothing to say
/// (the archive is closed, or this computer cannot run smart search).
#[must_use]
pub fn home(w: &Value) -> Option<(Status, Option<Card>)> {
    let s = parse(&w["search"]);
    s.available.then(|| (s, card_view::parse(&w["gpu"])))
}

/// Smart search is switched on, and this computer has it.
#[must_use]
pub fn on(w: &Value) -> bool {
    let s = parse(&w["search"]);
    s.available && s.on
}

/// Smart search cannot go on: Home "needs a look".
#[must_use]
pub fn failed(w: &Value) -> bool {
    let s = parse(&w["search"]);
    s.available && s.phase == Phase::Failed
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use serde_json::json;

    fn en() -> Value {
        serde_json::from_str(include_str!("../../../ui/live/i18n/en.json")).unwrap()
    }

    /// A clock that stands at 17:00.
    fn at(secs: i64) -> (Option<String>, String) {
        let min = 17 * 60 + secs.div_euclid(60);
        let day = (!(0..24 * 60).contains(&min)).then(|| "24 Dec".to_string());
        let min = min.rem_euclid(24 * 60);
        (day, format!("{:02}:{:02}", min / 60, min % 60))
    }

    fn status(more: Value) -> Status {
        let mut v = json!({"available": true, "model": "small", "on": true,
            "phase": "indexing", "done": 4812, "total": 12640});
        for (k, x) in more.as_object().unwrap() {
            v[k] = x.clone();
        }
        parse(&v)
    }

    fn text(l: &Line) -> String {
        let en = include_str!("../../../ui/live/i18n/en.json");
        l.text(&crate::i18n::Texts::from_json(en).unwrap())
    }

    fn says(s: &Status, card: Option<&Card>) -> (String, String) {
        let v = view(s, card, &at);
        let say: Vec<String> = v.say.iter().map(text).collect();
        (text(&v.head), say.join(" "))
    }

    fn card(phase: &str, driver: bool) -> Card {
        card_view::parse(&json!({"name": "X", "needs_driver": driver, "phase": phase})).unwrap()
    }

    /// alpd serves these under /api/v1/live/; without the prefix the screen
    /// got "Not found" (owner's test of 0.3).
    #[test]
    fn the_calls_go_to_alpds_live_api() {
        for p in [STATUS, ON, OFF, STOP, START] {
            assert!(p.starts_with("live/ml/"), "{p}");
        }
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
            assert!(home(&json!({ "search": v })).is_none());
            assert!(!on(&json!({ "search": v })));
        }
        let there = |b: bool| json!({"search": {"available": b, "on": true}});
        assert!(on(&there(true)) && !on(&there(false)));
    }

    #[test]
    fn a_scan_says_how_far_it_is_and_how_long_it_takes() {
        let s = status(json!({"per_hour": 610}));
        let (head, say) = says(&s, None);
        assert_eq!(head, "Looking at your photos");
        assert_eq!(
            say,
            "About 13 hours left. It goes on in the background, and backups come first."
        );
        let v = view(&s, None, &at);
        assert_eq!((v.press, v.count), (Some(Press::Stop), Some((4812, 12640))));
        // The speed is not known yet: no guess.
        let (_, say) = says(&status(json!({})), None);
        assert_eq!(say, "It goes on in the background, and backups come first.");
        let s = status(json!({"per_hour": 100}));
        assert!(says(&s, None).1.starts_with("About 3 days left."));
        let s = status(json!({"per_hour": 9000}));
        assert!(says(&s, None).1.starts_with("About 1 hour left."));
    }

    #[test]
    fn heat_is_said_with_its_part() {
        let s = status(json!({"per_hour": 180, "hot": ["processor", 93]}));
        let (head, say) = says(&s, None);
        assert_eq!(head, "Looking at your photos, slowly");
        assert_eq!(
            say,
            "The computer is hot, so the scan slows down until it cools. About 44 hours left."
        );
        let d = details(&s, None, &at);
        let slow = d.iter().find(|d| d.0 == "search4.d.slow").unwrap();
        assert_eq!(text(&slow.1), "Heat: processor at 93 °C");
        assert!(slow.2);
    }

    #[test]
    fn a_stopped_scan_says_so_until_it_is_started() {
        // alpd: the photo service has nothing going, so "ready".
        for phase in ["ready", "starting"] {
            let s = status(json!({"phase": phase, "stopped": true}));
            let v = view(&s, None, &at);
            assert_eq!(text(&v.head), "The scan is stopped");
            assert_eq!((v.press, v.bar), (Some(Press::Start), Bar::Stands));
            assert_eq!(v.finished, None);
        }
    }

    #[test]
    fn a_failure_names_the_time_of_the_next_try() {
        let s = status(json!({"phase": "failed", "ended": true, "again_secs": 2400}));
        let (head, say) = says(&s, None);
        assert_eq!(head, "The scan cannot go on");
        assert_eq!(
            say,
            "Smart search stopped five times. Your photos are safe. It tries again by itself at 17:40."
        );
        let s = status(json!({"phase": "failed", "again_secs": 86400}));
        assert!(says(&s, None).1.ends_with("at 17:00, 24 Dec."));
        // Another reason, and nobody knows when: neither is made up.
        let (_, say) = says(&status(json!({"phase": "failed"})), None);
        assert_eq!(say, "Smart search did not start. Your photos are safe.");
        assert!(failed(
            &json!({"search": {"available": true, "on": true, "phase": "failed"}})
        ));
        assert!(!failed(
            &json!({"search": {"available": true, "on": false, "phase": "failed"}})
        ));
    }

    #[test]
    fn done_is_news_on_the_same_day_only() {
        let s = status(json!({"phase": "ready", "done": 12640, "last_secs": 10080}));
        let v = view(&s, None, &at);
        assert_eq!((v.press, v.bar), (Some(Press::Again), Bar::Done));
        assert_eq!(v.finished.as_deref(), Some("14:12"));
        let s = status(json!({"phase": "ready", "done": 12640, "last_secs": 90000}));
        assert_eq!(view(&s, None, &at).finished, None);
        // Not "all", when some could not be read.
        for more in [
            json!({"phase": "ready", "missing": 3, "last_secs": 60}),
            json!({"phase": "ready", "done": null, "last_secs": 60}),
        ] {
            let v = view(&status(more), None, &at);
            assert_eq!((v.finished, v.tone), (None, Tone::Plain));
            assert_eq!(text(&v.head), "Scan finished");
        }
    }

    #[test]
    fn the_first_start_and_a_later_one_are_told_apart() {
        let s = status(json!({"phase": "starting", "done": 0}));
        assert_eq!(
            says(&s, None).1,
            "The first photos are searchable in a few minutes."
        );
        let s = status(json!({"phase": "starting"}));
        assert_eq!(says(&s, None).1, "Smart search is starting.");
    }

    #[test]
    fn a_wait_says_for_what() {
        let wait = |k: &str| status(json!({"phase": "waiting", "wait": k}));
        let (head, say) = says(&wait("card3.wait.offer"), Some(&card("offer", true)));
        assert_eq!(head, "Waiting for the graphics card");
        assert_eq!(
            say,
            "The scan starts when its driver is installed, or now with the processor."
        );
        let (_, amd) = says(&wait("card3.wait.offer"), Some(&card("offer", false)));
        assert!(!amd.contains("driver"), "{amd}");
        assert_eq!(says(&wait("search3.wait.photos"), None).0, "Getting ready");
        // A key nobody knows is never shown as it is.
        assert_eq!(
            says(&wait("<b>x</b>"), None).1,
            en()["search3.wait"].as_str().unwrap()
        );
    }

    #[test]
    fn details_leave_out_what_is_not_known() {
        let names = |s: &Status| -> Vec<&'static str> {
            details(s, None, &at).iter().map(|d| d.0).collect()
        };
        let s = status(json!({"done": null, "total": null}));
        assert_eq!(names(&s), ["search4.d.slow", "search4.d.on"]);
        // While it looks nobody knows which photos cannot be read.
        assert!(!names(&status(json!({}))).contains(&"search4.d.missing"));
        let s = status(json!({"phase": "ready", "done": 12637, "missing": 3, "last_secs": 90000}));
        let d: Vec<String> = details(&s, None, &at).iter().map(|d| text(&d.1)).collect();
        assert_eq!(
            d,
            [
                "12,637 of 12,640",
                "0",
                "3",
                "Not scanning now",
                "Nothing",
                "24 Dec, 16:00",
                "This computer's processor. Nothing goes to the internet."
            ]
        );
        let d = details(&s, Some(&card("ready", true)), &at);
        assert_eq!(
            text(&d.last().unwrap().1),
            "The graphics card. Nothing goes to the internet."
        );
    }

    #[test]
    fn counts_never_go_past_the_total() {
        let s = status(json!({"done": 9, "total": 5}));
        assert_eq!(s.count, Some((5, 5)));
        assert!((fraction(s.count) - 1.0).abs() < 1e-9);
        assert!(fraction(Some((0, 0))).abs() < 1e-9);
        assert!(fraction(None).abs() < 1e-9);
    }

    /// Every key written here is in the English texts, and every text of
    /// smart search is used here, or by the gallery's page or the rows.
    #[test]
    fn keys_and_texts_match() {
        let en = en();
        let here = concat!(
            include_str!("search_view.rs"),
            include_str!("search_page.rs"),
            include_str!("card_view.rs"),
        );
        let used: BTreeSet<&str> = here
            .split('"')
            .filter(|s| s.starts_with("search3.") || s.starts_with("search4."))
            .filter(|s| !s.ends_with('.'))
            .collect();
        for k in &used {
            assert!(en[*k].is_string(), "{k} is not in en.json");
        }
        for k in en.as_object().unwrap().keys() {
            if k.starts_with("search3.") || k.starts_with("search4.") {
                assert!(
                    used.contains(k.as_str()) || k.starts_with("search4.page."),
                    "{k} is used nowhere"
                );
            }
        }
    }

    /// The gallery's page has its words in itself (it cannot read ours):
    /// they are the same as `search4.page.*`.
    #[test]
    fn the_gallery_page_says_the_same() {
        let js = include_str!("../../../image/extra/usr/share/alp/immich/gallery.js");
        let en = en();
        let mut n = 0;
        for (k, v) in en.as_object().unwrap() {
            if k.starts_with("search4.page.") {
                let v = v.as_str().unwrap();
                assert!(js.contains(&format!("\"{v}\"")), "{k} is not in gallery.js");
                n += 1;
            }
        }
        assert_eq!(n, 13);
    }
}
