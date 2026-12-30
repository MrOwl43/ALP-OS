// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Notifications and logs in 0.3 (plan 0.3 S17, demo 0.28
//! `notifications25`, local-model task L7): category buttons with counts
//! (All, Network, System, Alerts, Access), a search box, "Show history" or
//! "Hide history" (only today's), Clear, and the rows grouped by day
//! (Today, Yesterday, then the date) with the newest first.
//!
//! Pure model over the screen's message list ([`crate::set::Msg`]), no GTK.
//! The five kinds of 0.2.88 ([`crate::msgkind`]) stay as each row's colour
//! and icon; these categories only sort the page. Demo 0.27 also had a
//! CPU category; demo 0.28 dropped it, and 0.28 wins.

use serde_json::{Value, json};

use crate::set::{Lv, Msg};

/// A category button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    All,
    Network,
    System,
    Alerts,
    Access,
}

impl Category {
    pub const ALL: [Category; 5] = [
        Category::All,
        Category::Network,
        Category::System,
        Category::Alerts,
        Category::Access,
    ];

    pub fn label_key(self) -> &'static str {
        match self {
            Category::All => "notes3.cat.all",
            Category::Network => "notes3.cat.network",
            Category::System => "notes3.cat.system",
            Category::Alerts => "notes3.cat.alerts",
            Category::Access => "notes3.cat.access",
        }
    }

    /// The drawing on the button.
    pub fn icon(self) -> &'static str {
        match self {
            Category::All => "alp:list",
            Category::Network => "alp:wifi",
            Category::System => "alp:chip",
            Category::Alerts => "alp:warn",
            Category::Access => "alp:lockC",
        }
    }
}

/// Key prefixes of messages about the network and remote access.
const NETWORK: &[&str] = &["network.", "wifi.", "tunnel.", "clock.", "remote."];
/// Key prefixes of messages about who got in: passwords, sign-ins, the
/// terminals, phones being paired, recovery words.
const ACCESS: &[&str] = &[
    "password.",
    "console.",
    "lock.",
    "terminal.",
    "admin_shell.",
    "user_shell.",
    "pair.",
    "recovery.",
    "phone.",
];

/// The category a message belongs to (never `All`). A problem (warning or
/// error) is an alert whatever it is about, so the Alerts count is what
/// needs a look.
pub fn category(m: &Msg) -> Category {
    if matches!(m.level, Lv::Bad | Lv::Warn) {
        return Category::Alerts;
    }
    let key = m.key.as_deref().unwrap_or("");
    if NETWORK.iter().any(|p| key.starts_with(p)) {
        Category::Network
    } else if ACCESS.iter().any(|p| key.starts_with(p)) {
        Category::Access
    } else {
        Category::System
    }
}

/// What the person chose on the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub category: Category,
    pub search: String,
    /// "Show history" (every day) or "Hide history" (today only).
    pub history: bool,
}

impl Default for Query {
    fn default() -> Self {
        Query {
            category: Category::All,
            search: String::new(),
            history: true,
        }
    }
}

/// The heading of a day group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Day {
    Today,
    Yesterday,
    /// Days ago, 2 to 6: the number.
    Ago(String),
    /// `YYYY-MM-DD`.
    Date(String),
}

impl Day {
    /// The text: a key for Today and Yesterday, a key with its number
    /// (`{n}`) for the last week, the date as it is.
    pub fn key_or_date(&self) -> (&'static str, Option<&str>) {
        match self {
            Day::Today => ("notes3.today", None),
            Day::Yesterday => ("notes3.yesterday", None),
            Day::Ago(n) => ("notes3.days", Some(n.as_str())),
            Day::Date(d) => ("", Some(d.as_str())),
        }
    }
}

/// One day's rows, newest first.
#[derive(Debug, Clone, PartialEq)]
pub struct Group<'a> {
    pub day: Day,
    pub rows: Vec<&'a Msg>,
}

/// The page.
#[derive(Debug, Clone, PartialEq)]
pub struct NotesView<'a> {
    /// Each category button with its count (after search and history).
    pub counts: Vec<(Category, usize)>,
    pub groups: Vec<Group<'a>>,
    /// Text key when there are no rows.
    pub empty_key: Option<&'static str>,
    /// Show the Clear button.
    pub can_clear: bool,
}

/// Days since 1970 in local time (`offset`: seconds east of UTC).
fn local_day(t: u64, offset: i64) -> i64 {
    (t as i64 + offset).div_euclid(86_400)
}

/// `YYYY-MM-DD` for days since 1970 (H. Hinnant's civil_from_days).
pub fn date_of(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

fn day_of(d: i64, today: i64) -> Day {
    if d >= today {
        // A clock ahead of ours still counts as today.
        Day::Today
    } else if d == today - 1 {
        Day::Yesterday
    } else if d > today - 7 {
        Day::Ago((today - d).to_string())
    } else {
        Day::Date(date_of(d))
    }
}

fn found(m: &Msg, words: &[String]) -> bool {
    let hay = format!(
        "{} {} {} {}",
        m.text,
        m.key.as_deref().unwrap_or(""),
        m.detail.as_deref().unwrap_or(""),
        m.code.as_deref().unwrap_or("")
    )
    .to_lowercase();
    words.iter().all(|w| hay.contains(w))
}

/// Build the page from the message list at `now`; `offset` says how many
/// seconds east of UTC the computer's time zone is at a moment (another
/// number in summer than in winter).
pub fn notes_view<'a>(
    list: &'a [Msg],
    q: &Query,
    now: u64,
    offset: &dyn Fn(u64) -> i64,
) -> NotesView<'a> {
    let local = |t: u64| local_day(t, offset(t));
    let words: Vec<String> = q.search.split_whitespace().map(str::to_lowercase).collect();
    let today = local(now);
    let base: Vec<&Msg> = list
        .iter()
        .filter(|m| q.history || local(m.time) >= today)
        .filter(|m| found(m, &words))
        .collect();
    let counts = Category::ALL
        .iter()
        .map(|c| {
            let n = base
                .iter()
                .filter(|m| *c == Category::All || category(m) == *c)
                .count();
            (*c, n)
        })
        .collect();
    let mut rows: Vec<&Msg> = base
        .into_iter()
        .filter(|m| q.category == Category::All || category(m) == q.category)
        .collect();
    rows.sort_by_key(|m| std::cmp::Reverse(m.time));
    let mut groups: Vec<Group> = Vec::new();
    for m in rows {
        let day = day_of(local(m.time), today);
        match groups.last_mut() {
            Some(g) if g.day == day => g.rows.push(m),
            _ => groups.push(Group { day, rows: vec![m] }),
        }
    }
    let empty_key = groups.is_empty().then_some(if list.is_empty() {
        "notes3.empty.new"
    } else {
        "notes3.empty"
    });
    NotesView {
        counts,
        groups,
        empty_key,
        can_clear: !list.is_empty(),
    }
}

/// Messages of one log at most, as alpd takes them.
const LOG_MOST: usize = 400;

/// And their size: alpd takes 64 KiB with the disk's name around them.
const LOG_BYTES: usize = 60 * 1024;

/// The messages for "Save log to USB", newest first: only names ALP-OS
/// knows (the text's key, the error, the code), never the words themselves.
/// Free text can hold what somebody typed, so it does not leave the screen.
pub fn log_messages(list: &[Msg], key_of: &dyn Fn(&str) -> Option<String>) -> Vec<Value> {
    let mut rows: Vec<&Msg> = list.iter().collect();
    rows.sort_by_key(|m| std::cmp::Reverse(m.time));
    rows.into_iter()
        .take(LOG_MOST)
        .map(|m| {
            json!({
                "time": m.time,
                "category": match category(m) {
                    Category::Network => "network",
                    Category::System | Category::All => "system",
                    Category::Alerts => "alerts",
                    Category::Access => "access",
                },
                "level": match m.level {
                    Lv::Info => "info",
                    Lv::Warn => "warn",
                    Lv::Bad => "bad",
                },
                "text": key_of(&m.text),
                "key": m.key,
                "code": m.code,
            })
        })
        .scan(0, |size, m: Value| {
            *size += m.to_string().len() + 1;
            (*size <= LOG_BYTES).then_some(m)
        })
        .collect()
}

/// Every text key this module names (checked against en.json).
pub const KEYS: &[&str] = &[
    "notes3.title",
    "notes3.cat.all",
    "notes3.cat.network",
    "notes3.cat.system",
    "notes3.cat.alerts",
    "notes3.cat.access",
    "notes3.search",
    "notes3.history.show",
    "notes3.history.hide",
    "notes3.history.heading",
    "notes3.history.view",
    "notes3.clear",
    "notes3.save",
    "notes3.save.which",
    "notes3.save.none",
    "notes3.save.busy",
    "notes3.save.done",
    "notes3.today",
    "notes3.yesterday",
    "notes3.empty",
    "notes3.empty.new",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Texts;

    const NOW: u64 = 1_766_400_000; // 2025-12-22 10:40 UTC
    const DAY: u64 = 86_400;

    fn msg(id: &str, t: u64, level: Lv, key: Option<&str>, text: &str) -> Msg {
        let mut m = Msg::new(id, level, text);
        m.time = t;
        m.key = key.map(str::to_string);
        m
    }

    fn list() -> Vec<Msg> {
        vec![
            msg(
                "a",
                NOW - 60,
                Lv::Info,
                Some("wifi.connected"),
                "Connected to Home",
            ),
            msg(
                "b",
                NOW - 600,
                Lv::Info,
                Some("password.change"),
                "ALP-OS Password changed",
            ),
            msg(
                "c",
                NOW - 3600,
                Lv::Warn,
                Some("archive.space_low"),
                "The disk is nearly full",
            ),
            msg(
                "d",
                NOW - DAY,
                Lv::Info,
                Some("update.done"),
                "ALP-OS was updated",
            ),
            msg(
                "e",
                NOW - 3 * DAY,
                Lv::Bad,
                Some("immich.failed"),
                "The gallery did not start",
            ),
            msg("f", NOW - 2 * 3600, Lv::Info, None, "Phone backup finished"),
        ]
    }

    fn count(v: &NotesView, c: Category) -> usize {
        v.counts.iter().find(|(k, _)| *k == c).unwrap().1
    }

    #[test]
    fn categories() {
        let l = list();
        let cats: Vec<Category> = l.iter().map(category).collect();
        assert_eq!(
            cats,
            [
                Category::Network,
                Category::Access,
                Category::Alerts,
                Category::System,
                Category::Alerts,
                Category::System
            ]
        );
    }

    #[test]
    fn counts_and_day_groups_newest_first() {
        let l = list();
        let v = notes_view(&l, &Query::default(), NOW, &|_| 0);
        assert_eq!(count(&v, Category::All), 6);
        assert_eq!(count(&v, Category::Alerts), 2);
        assert_eq!(count(&v, Category::Network), 1);
        let days: Vec<&Day> = v.groups.iter().map(|g| &g.day).collect();
        assert_eq!(days, [&Day::Today, &Day::Yesterday, &Day::Ago("3".into())]);
        let today: Vec<&str> = v.groups[0].rows.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(today, ["a", "b", "c", "f"]);
        assert!(v.can_clear && v.empty_key.is_none());
    }

    #[test]
    fn a_category_filters_rows_but_counts_stay() {
        let l = list();
        let q = Query {
            category: Category::Alerts,
            ..Query::default()
        };
        let v = notes_view(&l, &q, NOW, &|_| 0);
        assert_eq!(v.groups.iter().map(|g| g.rows.len()).sum::<usize>(), 2);
        assert_eq!(count(&v, Category::All), 6);
    }

    #[test]
    fn search_is_every_word_any_case() {
        let l = list();
        let q = Query {
            search: "  GALLERY start ".into(),
            ..Query::default()
        };
        let v = notes_view(&l, &q, NOW, &|_| 0);
        assert_eq!(count(&v, Category::All), 1);
        let q = Query {
            search: "wifi".into(),
            ..Query::default()
        };
        assert_eq!(
            count(&notes_view(&l, &q, NOW, &|_| 0), Category::Network),
            1
        );
        let q = Query {
            search: "nothing like this".into(),
            ..Query::default()
        };
        assert_eq!(
            notes_view(&l, &q, NOW, &|_| 0).empty_key,
            Some("notes3.empty")
        );
    }

    #[test]
    fn hide_history_keeps_today() {
        let l = list();
        let q = Query {
            history: false,
            ..Query::default()
        };
        assert_eq!(count(&notes_view(&l, &q, NOW, &|_| 0), Category::All), 4);
    }

    #[test]
    fn clear_empties_the_page_and_the_time_is_taken_back() {
        let mut log = crate::set::ErrLog::default();
        log.add(msg("old", 0, Lv::Info, None, "old"), NOW - 60);
        log.clear(NOW - 30);
        let shown = log.shown();
        let v = notes_view(&shown, &Query::default(), NOW, &|_| 0);
        assert_eq!(v.empty_key, Some("notes3.empty.new"));
        assert!(!v.can_clear);
        // After a restart of the screen: the kept time, unless it is ahead of
        // the clock.
        let mut log = crate::set::ErrLog::default();
        log.add(msg("old", 0, Lv::Info, None, "old"), NOW - 60);
        assert!(!log.clear_kept(NOW + 60, NOW));
        assert!(log.clear_kept(NOW - 30, NOW) && log.shown().is_empty());
        // Cleared while the clock was ahead: a new message still shows.
        let mut log = crate::set::ErrLog::default();
        log.clear(5000);
        assert!(log.clear_kept(5000, 1000));
        log.add(msg("new", 0, Lv::Info, None, "new"), 1001);
        assert_eq!(log.shown().len(), 1);
    }

    #[test]
    fn days_follow_the_local_time_zone() {
        // 23:30 UTC yesterday is already today two hours east.
        let late = NOW - NOW % DAY - 1800;
        let l = vec![msg("x", late, Lv::Info, None, "late")];
        let v = notes_view(&l, &Query::default(), NOW, &|_| 0);
        assert_eq!(v.groups[0].day, Day::Yesterday);
        let v = notes_view(&l, &Query::default(), NOW, &|_| 2 * 3600);
        assert_eq!(v.groups[0].day, Day::Today);
    }

    #[test]
    fn a_log_has_names_and_no_words() {
        let mut l = list();
        l[2].detail = Some("the password is hunter2".into());
        l[2].code = Some("ALP-STO-002".into());
        let mut odd = msg("odd", NOW, Lv::Bad, Some("media.busy"), "I typed hunter2");
        odd.step = Some("hunter2".into());
        l.push(odd);
        let key = |t: &str| (t == "The disk is nearly full").then(|| "st.full".to_string());
        let m = log_messages(&l, &key);
        assert_eq!(m.len(), l.len());
        let times: Vec<u64> = m.iter().filter_map(|m| m["time"].as_u64()).collect();
        assert!(times.is_sorted_by(|a, b| a >= b));
        assert!(!json!(m).to_string().contains("hunter2"));
        assert!(m[0]["text"].is_null() && m[0]["key"] == "media.busy");
        assert!(m.iter().any(|m| m["text"] == "st.full"
            && m["code"] == "ALP-STO-002"
            && m["category"] == "alerts"));
        // As alpd's limit of a question, 64 KiB.
        let long: Vec<Msg> = (0..900)
            .map(|n| msg("x", NOW - n, Lv::Info, Some("password.wrong"), "x"))
            .collect();
        let m = log_messages(&long, &|_| Some("a.key.of.some.length.in.the.texts".into()));
        assert_eq!(m.len(), 400);
        assert!(json!(m).to_string().len() < 64 << 10);
    }

    #[test]
    fn dates() {
        assert_eq!(date_of(0), "1970-01-01");
        assert_eq!(date_of(11_017), "2000-03-01");
        assert_eq!(date_of(11_016), "2000-02-29");
        assert_eq!(date_of(20_444), "2025-12-22");
        assert_eq!(date_of(-1), "1969-12-31");
    }

    #[test]
    fn every_key_exists_in_the_english_texts() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        for k in KEYS {
            assert!(t.get(k).is_some(), "missing text {k}");
        }
    }
}
