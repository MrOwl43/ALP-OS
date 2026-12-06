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
pub const CHANGE_KEYS: [&str; 4] = [
    "recovery.replace",
    "password.change",
    "encryption.on",
    "encryption.off",
];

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
    fn test_kind_mapping() {
        // Change
        let m = msg("any", Lv::Bad, Some("password.change"));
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
