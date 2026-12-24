// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings in 0.3 (plan 0.3 S15, demo 0.28 `SETTABS` and `SETGROUPS`):
//! fourteen tabs in four groups, System, ALP-OS, Disks and Advanced, with
//! About open first (Gallery joined them later: owner, 2026-12-24). Pure model, no GTK: the Settings window builds its
//! side list from [`groups`] instead of its own literal list.
//!
//! Tab ids are the page names the Settings window already uses
//! (`phones`, `password`, `disk`, `network`, `display`, `time`, `power`,
//! `about`, `advanced`), so the existing pages stay where they are. Three
//! tabs are new in the demo: `sound` (ADR 0059), `notes` (Notifications and logs, its
//! own page since 0.3 S17) and `disks` (All disks, today Advanced > Disks); [`Tab::page_today`] says what shows them until they
//! get their own page. The Family Chain page stays out of the list (owner
//! 2026-12-12: hidden until the feature is ready).

/// One tab in the side list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tab {
    /// The page name in the Settings stack.
    pub id: &'static str,
    /// Text key of its name (`set3.tab.<id>`).
    pub label_key: &'static str,
    /// Symbolic icon name (Adwaita), for the row and the page heading.
    pub icon: &'static str,
    /// Asks for the ALP-OS Password before it opens (today only Advanced).
    pub needs_password: bool,
}

impl Tab {
    /// What shows this tab today: its own Settings page, or, for a tab the
    /// demo added, where its contents are now: `advanced/disks` (Advanced > Disks, behind the
    /// password). `None`: nothing yet, the page says "Coming soon".
    pub fn page_today(&self) -> Option<&'static str> {
        match self.id {
            "disks" => Some("advanced/disks"),
            id => Some(id),
        }
    }
}

/// A heading and its tabs, in the order the demo shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Group {
    /// Text key of the heading (`set3.group.<name>`).
    pub label_key: &'static str,
    pub tabs: &'static [Tab],
}

const fn tab(id: &'static str, label_key: &'static str, icon: &'static str) -> Tab {
    Tab {
        id,
        label_key,
        icon,
        needs_password: false,
    }
}

const SYSTEM: &[Tab] = &[
    tab("display", "set3.tab.display", "display-brightness-symbolic"),
    tab(
        "time",
        "set3.tab.time",
        "preferences-desktop-locale-symbolic",
    ),
    tab("network", "set3.tab.network", "network-wireless-symbolic"),
    tab("sound", "set3.tab.sound", "audio-volume-high-symbolic"),
    tab("power", "set3.tab.power", "system-shutdown-symbolic"),
    tab("mouse", "set3.tab.mouse", "input-touchpad-symbolic"),
];

const ALP_OS: &[Tab] = &[
    tab("about", "set3.tab.about", "help-about-symbolic"),
    tab("phones", "set3.tab.phones", "phone-symbolic"),
    tab("gallery", "set3.tab.gallery", "image-x-generic-symbolic"),
    tab("password", "set3.tab.password", "dialog-password-symbolic"),
    tab(
        "notes",
        "set3.tab.notes",
        "preferences-system-notifications-symbolic",
    ),
];

const DISKS: &[Tab] = &[
    tab("disk", "set3.tab.disk", "drive-harddisk-symbolic"),
    tab("disks", "set3.tab.disks", "drive-multidisk-symbolic"),
];

const ADVANCED: &[Tab] = &[Tab {
    needs_password: true,
    ..tab(
        "advanced",
        "set3.tab.advanced",
        "applications-engineering-symbolic",
    )
}];

const GROUPS: &[Group] = &[
    Group {
        label_key: "set3.group.system",
        tabs: SYSTEM,
    },
    Group {
        label_key: "set3.group.alpos",
        tabs: ALP_OS,
    },
    Group {
        label_key: "set3.group.disks",
        tabs: DISKS,
    },
    Group {
        label_key: "set3.group.advanced",
        tabs: ADVANCED,
    },
];

/// The tab Settings opens on (demo: About).
pub const FIRST: &str = "about";

/// The groups, in order.
pub fn groups() -> &'static [Group] {
    GROUPS
}

/// Every tab, in side-list order.
pub fn tabs() -> impl Iterator<Item = &'static Tab> {
    GROUPS.iter().flat_map(|g| g.tabs.iter())
}

/// The tab with this id.
pub fn find(id: &str) -> Option<&'static Tab> {
    tabs().find(|t| t.id == id)
}

/// The tab to open for a request from elsewhere (a Home tile, a
/// notification, an old page name): an unknown or hidden name opens
/// [`FIRST`] instead of an empty page.
pub fn open(id: &str) -> &'static Tab {
    let id = match id {
        // Old page names and the demo's own short ids.
        "pass" | "recovery" => "password",
        "activity" | "msglog" | "logs" => "notes",
        "language" => "time",
        "backup" => "disk",
        other => other,
    };
    find(id)
        .or_else(|| find(FIRST))
        .expect("About is always a tab")
}

/// Every text key this module names (checked against en.json).
pub fn keys() -> impl Iterator<Item = &'static str> {
    GROUPS
        .iter()
        .map(|g| g.label_key)
        .chain(tabs().map(|t| t.label_key))
        .chain(["set3.soon"])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Texts;

    #[test]
    fn fourteen_tabs_in_four_groups() {
        let ids: Vec<Vec<&str>> = groups()
            .iter()
            .map(|g| g.tabs.iter().map(|t| t.id).collect())
            .collect();
        assert_eq!(
            ids,
            [
                vec!["display", "time", "network", "sound", "power", "mouse"],
                vec!["about", "phones", "gallery", "password", "notes"],
                vec!["disk", "disks"],
                vec!["advanced"],
            ]
        );
        assert_eq!(tabs().count(), 14);
    }

    #[test]
    fn ids_are_unique_and_chain_stays_hidden() {
        let ids: Vec<&str> = tabs().map(|t| t.id).collect();
        for (i, a) in ids.iter().enumerate() {
            assert!(!ids[i + 1..].contains(a), "{a} twice");
        }
        assert!(find("chain").is_none());
    }

    #[test]
    fn only_advanced_asks_for_the_password() {
        let asking: Vec<&str> = tabs().filter(|t| t.needs_password).map(|t| t.id).collect();
        assert_eq!(asking, ["advanced"]);
    }

    #[test]
    fn requests_land_on_a_real_tab() {
        assert_eq!(open("pass").id, "password");
        assert_eq!(open("activity").id, "notes");
        assert_eq!(open("disk").id, "disk");
        assert_eq!(open("chain").id, FIRST);
        assert_eq!(open("").id, FIRST);
        assert_eq!(open("../etc").id, FIRST);
    }

    #[test]
    fn todays_pages_cover_the_new_tabs() {
        assert_eq!(find("notes").unwrap().page_today(), Some("notes"));
        assert_eq!(find("disks").unwrap().page_today(), Some("advanced/disks"));
        assert_eq!(find("sound").unwrap().page_today(), Some("sound"));
        assert_eq!(find("about").unwrap().page_today(), Some("about"));
    }

    #[test]
    fn every_label_exists_in_the_english_texts() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        for k in keys() {
            assert!(t.get(k).is_some(), "missing text {k}");
        }
        assert_eq!(
            t.t(find("password").unwrap().label_key),
            "Password and recovery"
        );
    }
}
