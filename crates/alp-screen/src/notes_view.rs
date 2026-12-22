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

    /// Symbolic icon name for the button.
    pub fn icon(self) -> &'static str {
        match self {
            Category::All => "view-list-symbolic",
            Category::Network => "network-wireless-symbolic",
            Category::System => "computer-symbolic",
            Category::Alerts => "dialog-warning-symbolic",
            Category::Access => "system-lock-screen-symbolic",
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
    /// Clear was pressed at this time (seconds since 1970): older rows are
    /// history from then on, and gone while history is hidden.
    pub cleared_at: Option<u64>,
}

impl Default for Query {
    fn default() -> Self {
        Query {
            category: Category::All,
            search: String::new(),
            history: true,
            cleared_at: None,
        }
    }
}

/// The heading of a day group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Day {
    Today,
    Yesterday,
    /// `YYYY-MM-DD`.
    Date(String),
}

impl Day {
    /// The text: a key for Today and Yesterday, the date as it is.
    pub fn key_or_date(&self) -> (&'static str, Option<&str>) {
        match self {
            Day::Today => ("notes3.today", None),
            Day::Yesterday => ("notes3.yesterday", None),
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
    /// Show the "Notification history" heading (after Clear, history on).
    pub history_heading: bool,
    /// Show the Clear button (not after a Clear).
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

fn day_of(t: u64, now: u64, offset: i64) -> Day {
    let (d, today) = (local_day(t, offset), local_day(now, offset));
    if d >= today {
        // A clock ahead of ours still counts as today.
        Day::Today
    } else if d == today - 1 {
        Day::Yesterday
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

/// Build the page from the message list at `now`, `offset` seconds east of
/// UTC (the computer's time zone).
pub fn notes_view<'a>(list: &'a [Msg], q: &Query, now: u64, offset: i64) -> NotesView<'a> {
    let words: Vec<String> = q.search.split_whitespace().map(str::to_lowercase).collect();
    let today = local_day(now, offset);
    let base: Vec<&Msg> = list
        .iter()
        .filter(|m| q.history || local_day(m.time, offset) >= today)
        .filter(|m| q.history || q.cleared_at.is_none_or(|c| m.time > c))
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
        let day = day_of(m.time, now, offset);
        match groups.last_mut() {
            Some(g) if g.day == day => g.rows.push(m),
            _ => groups.push(Group { day, rows: vec![m] }),
        }
    }
    let empty_key = groups
        .is_empty()
        .then_some(if q.cleared_at.is_some() && !q.history {
            "notes3.empty.new"
        } else {
            "notes3.empty"
        });
    NotesView {
        counts,
        groups,
        empty_key,
        history_heading: q.cleared_at.is_some() && q.history,
        can_clear: q.cleared_at.is_none(),
    }
}

/// The most one saved log may be (alpd reads no larger question).
const LOG_BYTES: usize = 44 << 10;

/// The messages as lines of a file ("Save log to USB"), newest first:
/// `2026-12-22 14:05 | Alerts | The disk is nearly full | …`. `when` writes a
/// time, `name` a category. alpd takes out what looks like a secret. What
/// has to do with the Secret folder is left out: the file is given to others.
pub fn log_lines(
    list: &[Msg],
    head: &str,
    when: &dyn Fn(u64) -> String,
    name: &dyn Fn(Category) -> String,
) -> Vec<String> {
    let mut rows: Vec<&Msg> = list
        .iter()
        .filter(|m| !m.key.as_deref().is_some_and(|k| k.starts_with("secret.")))
        .collect();
    rows.sort_by_key(|m| std::cmp::Reverse(m.time));
    let mut out = vec![head.to_string(), String::new()];
    let mut bytes = head.len();
    for m in rows {
        let mut l = format!("{} | {} | {}", when(m.time), name(category(m)), m.text);
        for more in [&m.detail, &m.code].into_iter().flatten() {
            l = format!("{l} | {more}");
        }
        // Quotes and line ends take two in the question.
        bytes += 2 * l.len().min(1000) + 8;
        if bytes > LOG_BYTES * 5 / 4 || out.len() >= 400 {
            break;
        }
        out.push(l.chars().take(900).collect());
    }
    out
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
        let v = notes_view(&l, &Query::default(), NOW, 0);
        assert_eq!(count(&v, Category::All), 6);
        assert_eq!(count(&v, Category::Alerts), 2);
        assert_eq!(count(&v, Category::Network), 1);
        let days: Vec<&Day> = v.groups.iter().map(|g| &g.day).collect();
        assert_eq!(
            days,
            [
                &Day::Today,
                &Day::Yesterday,
                &Day::Date("2025-12-19".into())
            ]
        );
        let today: Vec<&str> = v.groups[0].rows.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(today, ["a", "b", "c", "f"]);
        assert!(v.can_clear && !v.history_heading && v.empty_key.is_none());
    }

    #[test]
    fn a_category_filters_rows_but_counts_stay() {
        let l = list();
        let q = Query {
            category: Category::Alerts,
            ..Query::default()
        };
        let v = notes_view(&l, &q, NOW, 0);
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
        let v = notes_view(&l, &q, NOW, 0);
        assert_eq!(count(&v, Category::All), 1);
        let q = Query {
            search: "wifi".into(),
            ..Query::default()
        };
        assert_eq!(count(&notes_view(&l, &q, NOW, 0), Category::Network), 1);
        let q = Query {
            search: "nothing like this".into(),
            ..Query::default()
        };
        assert_eq!(notes_view(&l, &q, NOW, 0).empty_key, Some("notes3.empty"));
    }

    #[test]
    fn hide_history_keeps_today_and_clear_empties_it() {
        let l = list();
        let mut q = Query {
            history: false,
            ..Query::default()
        };
        let v = notes_view(&l, &q, NOW, 0);
        assert_eq!(count(&v, Category::All), 4);
        q.cleared_at = Some(NOW - 30);
        let v = notes_view(&l, &q, NOW, 0);
        assert_eq!(v.empty_key, Some("notes3.empty.new"));
        assert!(!v.can_clear);
        // With history shown, everything is still there under its heading.
        q.history = true;
        let v = notes_view(&l, &q, NOW, 0);
        assert_eq!(count(&v, Category::All), 6);
        assert!(v.history_heading);
    }

    #[test]
    fn days_follow_the_local_time_zone() {
        // 23:30 UTC yesterday is already today two hours east.
        let late = NOW - NOW % DAY - 1800;
        let l = vec![msg("x", late, Lv::Info, None, "late")];
        let v = notes_view(&l, &Query::default(), NOW, 0);
        assert_eq!(v.groups[0].day, Day::Yesterday);
        let v = notes_view(&l, &Query::default(), NOW, 2 * 3600);
        assert_eq!(v.groups[0].day, Day::Today);
    }

    #[test]
    fn a_log_file_is_newest_first_and_not_too_long() {
        let mut l = list();
        l[2].detail = Some("WD, 12 GB free".into());
        let when = |t: u64| format!("t{}", NOW - t);
        let name = |c: Category| format!("{c:?}");
        let f = log_lines(&l, "ALP-OS 0.3.0", &when, &name);
        assert_eq!(f[0], "ALP-OS 0.3.0");
        assert_eq!(f[2], "t60 | Network | Connected to Home");
        assert_eq!(
            f[4],
            "t3600 | Alerts | The disk is nearly full | WD, 12 GB free"
        );
        assert_eq!(f.len(), 8);
        // Not a word of the Secret folder.
        l[2].key = Some("secret.not_deleted".into());
        assert_eq!(log_lines(&l, "", &when, &name).len(), 7);
        let long: Vec<Msg> = (0..300)
            .map(|n| msg("x", NOW - n, Lv::Info, None, &"\"".repeat(2000)))
            .collect();
        let f = log_lines(&long, "", &when, &name);
        // As the question to alpd, with its limit of 64 KiB.
        assert!(serde_json::to_string(&f).unwrap().len() < 63 << 10);
        assert!(f.len() > 20);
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
