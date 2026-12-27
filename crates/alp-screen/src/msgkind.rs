// SPDX-License-Identifier: AGPL-3.0-or-later
//! The five kinds of messages (0.2.88 messages plan): how a message maps
//! to a kind, its colour class, icon and text key, and the top-bar dot.

use crate::set::{Lv, Msg};

/// The possible message kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Tip,
    Info,
    Error,
    Approve,
    Change,
}

/// All kinds in the order used by the legend.
pub const ALL: [Kind; 5] = [
    Kind::Tip,
    Kind::Info,
    Kind::Error,
    Kind::Approve,
    Kind::Change,
];

/// Keys that map a message to the `Change` kind.
pub const CHANGE_KEYS: [&str; 5] = [
    "recovery.replace",
    "password.change",
    "encryption.on",
    "encryption.off",
    // The maintenance terminal was opened (ADR 0043).
    "admin_shell.open",
];

/// Title and text keys for alpd event kinds that have their own words.
pub fn event_text_keys(kind: &str) -> Option<(&'static str, &'static str)> {
    match kind {
        "pool.check" => Some(("msg.event.pool.check.title", "msg.event.pool.check")),
        _ => None,
    }
}

impl Kind {
    /// Colour class name for a kind.
    pub fn css_class(self) -> &'static str {
        match self {
            Kind::Tip => "msg-tip",
            Kind::Info => "msg-info",
            Kind::Error => "msg-error",
            Kind::Approve => "msg-approve",
            Kind::Change => "msg-change",
        }
    }

    /// Icon name for a kind.
    pub fn icon_name(self) -> &'static str {
        match self {
            Kind::Tip => "starred-symbolic",
            Kind::Info => "help-about-symbolic",
            Kind::Error => "dialog-error-symbolic",
            Kind::Approve => "dialog-password-symbolic",
            Kind::Change => "dialog-warning-symbolic",
        }
    }

    /// Text key for a kind.
    pub fn text_key(self) -> &'static str {
        match self {
            Kind::Tip => "msg.kind.tip",
            Kind::Info => "msg.kind.info",
            Kind::Error => "msg.kind.error",
            Kind::Approve => "msg.kind.approve",
            Kind::Change => "msg.kind.change",
        }
    }

    /// Rank of a kind, higher means more important.
    pub fn rank(self) -> u8 {
        match self {
            Kind::Error => 4,
            Kind::Approve => 3,
            Kind::Change => 2,
            Kind::Tip => 1,
            Kind::Info => 0,
        }
    }
}

/// Determine the kind of a message.
pub fn kind_of(m: &Msg) -> Kind {
    // Change keys
    if m.key.as_deref().is_some_and(|k| CHANGE_KEYS.contains(&k)) {
        return Kind::Change;
    }

    // Approve keys
    if m.id.starts_with("need:")
        || m.key
            .as_deref()
            .is_some_and(|k| k.starts_with("pair.request"))
    {
        return Kind::Approve;
    }

    // Error keys
    if m.level == Lv::Bad
        || m.key
            .as_deref()
            .is_some_and(|k| k == "disk.format" || k == "disk.wipe" || k == "disk.erase")
    {
        return Kind::Error;
    }

    // Tip keys
    if m.id.starts_with("rem:") || m.level == Lv::Warn {
        return Kind::Tip;
    }

    Kind::Info
}

/// Determine the top-bar dot kind from a list of messages.
pub fn dot(list: &[Msg], seen: u64) -> Option<Kind> {
    let mut best_kind = None;
    let mut best_rank = 0u8;

    for m in list {
        if m.resolved || m.time <= seen {
            continue;
        }
        let k = kind_of(m);
        let r = k.rank();
        if r > best_rank {
            best_rank = r;
            best_kind = Some(k);
            if r == 4 {
                break; // can't do better than Error
            }
        }
    }

    if best_rank > 0 { best_kind } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::set::{Lv, Msg};

    fn msg(id: &str, level: Lv, key: Option<&str>) -> Msg {
        let mut m = Msg::new(id, level, "text");
        m.time = 200;
        m.key = key.map(|k| k.to_string());
        m
    }

    #[test]
    fn pool_check_event_has_title_and_text() {
        let state = serde_json::json!({
            "events": [{
                "at": 1,
                "kind": "pool.check",
                "result": "done"
            }]
        });
        let mut log = crate::set::ErrLog::default();
        assert!(log.sync(&state, 100, &|k: &str| k.to_string()));
        let msg = log.list.iter().find(|m| m.id == "sv:1:pool.check").unwrap();
        assert_eq!(msg.key.as_deref(), Some("pool.check"));

        let (title, text) = event_text_keys("pool.check").unwrap();
        assert_eq!(
            (title, text),
            ("msg.event.pool.check.title", "msg.event.pool.check")
        );
        let en: serde_json::Value =
            serde_json::from_str(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        assert_eq!(en[title], "Photo disk check");
        assert_eq!(en[text], "The photo disks were checked");
        assert_eq!(event_text_keys("recovery.replace"), None);
    }

    #[test]
    fn test_kind_mapping() {
        // Change
        let m = msg("any", Lv::Bad, Some("password.change"));
        assert_eq!(kind_of(&m), Kind::Change);
        let m = msg("adminsh:1", Lv::Info, Some("admin_shell.open"));
        assert_eq!(kind_of(&m), Kind::Change);

        // Approve: id starts with need:
        let m = msg("need:foo", Lv::Info, None);
        assert_eq!(kind_of(&m), Kind::Approve);

        // Approve: key starts with pair.request
        let m = msg("any", Lv::Info, Some("pair.request123"));
        assert_eq!(kind_of(&m), Kind::Approve);

        // Error: level Bad
        let m = msg("any", Lv::Bad, None);
        assert_eq!(kind_of(&m), Kind::Error);

        // Error: disk.format
        let m = msg("any", Lv::Info, Some("disk.format"));
        assert_eq!(kind_of(&m), Kind::Error);

        // Error: disk.wipe
        let m = msg("any", Lv::Info, Some("disk.wipe"));
        assert_eq!(kind_of(&m), Kind::Error);

        // Error: disk.erase
        let m = msg("any", Lv::Info, Some("disk.erase"));
        assert_eq!(kind_of(&m), Kind::Error);

        // Tip: id starts with rem:
        let m = msg("rem:foo", Lv::Info, None);
        assert_eq!(kind_of(&m), Kind::Tip);

        // Tip: level Warn
        let m = msg("any", Lv::Warn, None);
        assert_eq!(kind_of(&m), Kind::Tip);

        // Info: default
        let m = msg("any", Lv::Info, None);
        assert_eq!(kind_of(&m), Kind::Info);
    }

    #[test]
    fn test_ranks() {
        assert_eq!(Kind::Info.rank(), 0);
        assert_eq!(Kind::Tip.rank(), 1);
        assert_eq!(Kind::Change.rank(), 2);
        assert_eq!(Kind::Approve.rank(), 3);
        assert_eq!(Kind::Error.rank(), 4);
    }

    #[test]
    fn test_css_icon_text_key() {
        for &k in ALL.iter() {
            assert!(!k.css_class().is_empty());
            assert!(!k.icon_name().is_empty());
            assert!(!k.text_key().is_empty());
        }
    }

    #[test]
    fn test_dot_empty() {
        let list: Vec<Msg> = vec![];
        assert_eq!(dot(&list, 0), None);
    }

    #[test]
    fn test_dot_all_resolved() {
        let mut m = msg("any", Lv::Info, None);
        m.resolved = true;
        assert_eq!(dot(&[m], 0), None);
    }

    #[test]
    fn test_dot_all_old() {
        let mut m = msg("any", Lv::Info, None);
        m.time = 50; // older than seen
        assert_eq!(dot(&[m], 100), None);
    }

    #[test]
    fn test_dot_only_info() {
        let m = msg("any", Lv::Info, None);
        assert_eq!(dot(&[m], 0), None);
    }

    #[test]
    fn test_dot_precedence() {
        let error = msg("err", Lv::Bad, None);
        let approve = msg("app", Lv::Info, Some("pair.request123"));
        let change = msg("chg", Lv::Info, Some("password.change"));
        let tip = msg("rem:foo", Lv::Info, None);

        // Error should win
        assert_eq!(
            dot(
                &[tip.clone(), change.clone(), approve.clone(), error.clone()],
                0
            ),
            Some(Kind::Error)
        );

        // Without error, approve wins
        assert_eq!(
            dot(&[tip.clone(), change.clone(), approve.clone()], 0),
            Some(Kind::Approve)
        );

        // Without error/approve, change wins
        assert_eq!(dot(&[tip.clone(), change.clone()], 0), Some(Kind::Change));

        // Without error/approve/change, tip wins (dot should be Some(Tip))
        assert_eq!(dot(&[msg("rem:foo", Lv::Info, None)], 0), Some(Kind::Tip));
    }
}

#[cfg(test)]
mod acceptance {
    use super::*;
    use crate::set::{Lv, Msg};
    fn m(id: &str, lv: Lv, key: Option<&str>, time: u64, resolved: bool) -> Msg {
        let mut x = Msg::new(id, lv, "t");
        x.key = key.map(str::to_string);
        x.time = time;
        x.resolved = resolved;
        x
    }
    #[test]
    fn plan_mapping_and_dot() {
        assert_eq!(
            kind_of(&m("a", Lv::Bad, Some("encryption.off"), 1, false)),
            Kind::Change
        );
        assert_eq!(
            kind_of(&m("need:x", Lv::Bad, None, 1, false)),
            Kind::Approve
        );
        assert_eq!(
            kind_of(&m("a", Lv::Info, Some("pair.request.phone"), 1, false)),
            Kind::Approve
        );
        assert_eq!(kind_of(&m("rem:x", Lv::Bad, None, 1, false)), Kind::Error);
        assert_eq!(
            kind_of(&m("a", Lv::Info, Some("disk.wipe"), 1, false)),
            Kind::Error
        );
        assert_eq!(kind_of(&m("rem:x", Lv::Info, None, 1, false)), Kind::Tip);
        assert_eq!(kind_of(&m("a", Lv::Warn, None, 1, false)), Kind::Tip);
        assert_eq!(
            kind_of(&m("a", Lv::Info, Some("disk.formatx"), 1, false)),
            Kind::Info
        );
        assert_eq!(ALL.map(Kind::rank), [1, 0, 4, 3, 2]);
        assert_eq!(
            ALL.map(Kind::css_class),
            [
                "msg-tip",
                "msg-info",
                "msg-error",
                "msg-approve",
                "msg-change"
            ]
        );
        let l = [
            m("a", Lv::Info, None, 5, false),
            m("b", Lv::Warn, None, 5, false),
            m("c", Lv::Bad, None, 2, false),
            m("d", Lv::Bad, None, 9, true),
        ];
        assert_eq!(dot(&l, 3), Some(Kind::Tip));
        assert_eq!(dot(&l, 1), Some(Kind::Error));
        assert_eq!(dot(&l[..1], 0), None);
        assert_eq!(dot(&[], 0), None);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Errors,
    Changes,
    Approvals,
    Technical,
    Tips,
}

impl Filter {
    /// Return the i18n key for a filter.
    pub fn text_key(self) -> &'static str {
        match self {
            Filter::All => "msg.filter.all",
            Filter::Errors => "msg.filter.errors",
            Filter::Changes => "msg.filter.changes",
            Filter::Approvals => "msg.filter.approvals",
            Filter::Technical => "msg.filter.technical",
            Filter::Tips => "msg.filter.tips",
        }
    }
}

pub const FILTERS: [Filter; 6] = [
    Filter::All,
    Filter::Errors,
    Filter::Changes,
    Filter::Approvals,
    Filter::Technical,
    Filter::Tips,
];

fn matches(f: Filter, m: &Msg) -> bool {
    match f {
        Filter::All => true,
        Filter::Errors => kind_of(m) == Kind::Error,
        Filter::Changes => kind_of(m) == Kind::Change,
        Filter::Approvals => kind_of(m) == Kind::Approve,
        Filter::Tips => kind_of(m) == Kind::Tip,
        Filter::Technical => m.code.is_some() || m.detail.is_some(),
    }
}

/// Return matching messages, newest first (stable for equal times).
pub fn log_rows(list: &[Msg], f: Filter) -> Vec<&Msg> {
    let mut rows: Vec<&Msg> = list.iter().filter(|m| matches(f, m)).collect();
    rows.sort_by_key(|m| std::cmp::Reverse(m.time));
    rows
}

fn utc(t: u64) -> String {
    const SECS_PER_DAY: u64 = 86_400;
    let days = t / SECS_PER_DAY;
    // No clock says this (the year 5000 and later): the bare number.
    if days > 1_106_000 {
        return t.to_string();
    }
    let mut y: i32 = 1970;
    let mut d = days as i64;
    fn is_leap(y: i32) -> bool {
        (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
    }
    loop {
        let year_days = if is_leap(y) { 366 } else { 365 };
        if d >= year_days as i64 {
            d -= year_days as i64;
            y += 1;
        } else {
            break;
        }
    }
    let months = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let mut m = 1;
    let mut day = d as i32 + 1;
    for (i, &len) in months.iter().enumerate() {
        let l = if i == 1 && is_leap(y) { 29 } else { len };
        if day > l {
            day -= l;
            m += 1;
        } else {
            break;
        }
    }
    let hour = (t % SECS_PER_DAY) / 3_600;
    let minute = (t % 3_600) / 60;
    format!("{:04}-{:02}-{:02} {:02}:{:02}", y, m, day, hour, minute)
}

fn safe(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

fn kind_word(k: Kind) -> &'static str {
    match k {
        Kind::Tip => "tip",
        Kind::Info => "info",
        Kind::Error => "error",
        Kind::Approve => "approve",
        Kind::Change => "change",
    }
}

/// Return a textual log for the given filter.
pub fn log_text(list: &[Msg], f: Filter) -> String {
    let rows = log_rows(list, f);
    let mut out = String::new();
    for m in rows {
        let mut line = format!(
            "{} {} {}",
            utc(m.time),
            kind_word(kind_of(m)),
            safe(&m.text)
        );
        if let Some(ref c) = m.code {
            line.push_str(&format!(" [{}]", safe(c)));
        }
        line.push('\n');
        out.push_str(&line);
    }
    out
}

#[cfg(test)]
mod model_tests {
    use super::*;

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::set::{Lv, Msg};

        #[test]
        fn log_filters_and_text() {
            let msgs = vec![
                Msg {
                    id: "1".to_string(),
                    time: 0,
                    level: Lv::Info,
                    text: "First\nLine".to_string(),
                    code: None,
                    key: None,
                    step: None,
                    detail: None,
                    resolved: false,
                },
                Msg {
                    id: "2".to_string(),
                    time: 951_782_400,
                    level: Lv::Info,
                    text: "Error\tmsg".to_string(),
                    code: Some("E001".to_string()),
                    key: None,
                    step: None,
                    detail: Some("detail".to_string()),
                    resolved: false,
                },
                Msg {
                    id: "3".to_string(),
                    time: 1_764_982_861,
                    level: Lv::Info,
                    text: "Approve".to_string(),
                    code: None,
                    key: None,
                    step: None,
                    detail: None,
                    resolved: false,
                },
                Msg {
                    id: "4".to_string(),
                    time: 5_000,
                    level: Lv::Info,
                    text: "Change".to_string(),
                    code: None,
                    key: None,
                    step: None,
                    detail: None,
                    resolved: false,
                },
                Msg {
                    id: "5".to_string(),
                    time: 2_000,
                    level: Lv::Info,
                    text: "Tip".to_string(),
                    code: None,
                    key: None,
                    step: None,
                    detail: None,
                    resolved: false,
                },
            ];

            let all_expected = "\
2025-12-06 01:01 info Approve\n\
2000-02-29 00:00 info Error?msg [E001]\n\
1970-01-01 01:23 info Change\n\
1970-01-01 00:33 info Tip\n\
1970-01-01 00:00 info First?Line\n";
            assert_eq!(log_text(&msgs, Filter::All), all_expected);

            let errors_expected = "";
            assert_eq!(log_text(&msgs, Filter::Errors), errors_expected);

            let changes_expected = "";
            assert_eq!(log_text(&msgs, Filter::Changes), changes_expected);

            let approvals_expected = "";
            assert_eq!(log_text(&msgs, Filter::Approvals), approvals_expected);

            let technical_expected = "\
2000-02-29 00:00 info Error?msg [E001]\n";
            assert_eq!(log_text(&msgs, Filter::Technical), technical_expected);

            let tips_expected = "";
            assert_eq!(log_text(&msgs, Filter::Tips), tips_expected);

            assert_eq!(log_text(&[], Filter::All), "");
        }
    }
}

#[cfg(test)]
mod log_acceptance {
    use super::*;
    #[test]
    fn m3_acceptance() {
        let mk = |id: &str, lv: Lv, t: u64, code: Option<&str>, detail: Option<&str>| {
            let mut m = Msg::new(id, lv, &format!("{id}\nx"));
            m.time = t;
            m.code = code.map(str::to_string);
            m.detail = detail.map(str::to_string);
            m
        };
        let l = [
            mk("a", Lv::Info, 0, None, None),
            mk("b", Lv::Bad, 951782400, Some("E1"), Some("secret")),
            mk("rem:c", Lv::Info, 1764982861, None, None),
        ];
        assert_eq!(
            log_text(&l, Filter::All),
            "2025-12-06 01:01 tip rem:c?x\n2000-02-29 00:00 error b?x [E1]\n1970-01-01 00:00 info a?x\n"
        );
        assert_eq!(log_rows(&l, Filter::Errors).len(), 1);
        assert_eq!(log_rows(&l, Filter::Technical)[0].id, "b");
        assert_eq!(log_text(&[], Filter::All), "");
        assert!(!log_text(&l, Filter::All).contains("secret"));
        assert_eq!(FILTERS.map(Filter::text_key)[4], "msg.filter.technical");
    }
}
