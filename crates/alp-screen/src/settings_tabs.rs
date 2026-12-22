// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings in 0.3: nine tabs in three groups (UX review proposal 7,
//! approved 2026-12-22; before it twelve in four, plan 0.3 S15). What a
//! family looks for comes first: phones, disks, the password. Pure model,
//! no GTK: the Settings window builds its side list from [`groups`].
//!
//! Tab ids are the page names the Settings window already uses. Three old
//! tabs are part of another one now, and [`open`] still finds them:
//! `disks` (all disks) is on Disks (`disk`), and `power` and `sound` are on
//! Screen and power (`display`). There is no sound setting yet, so no tab
//! names one: when it comes, its rows belong on `display` and the tab's
//! text becomes "Screen, sound and power". The Family Chain page stays out
//! of the list (owner 2026-12-12: hidden until the feature is ready).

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

/// A heading and its tabs, in the order the side list shows them.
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

const PHOTOS: &[Tab] = &[
    tab("phones", "set3.tab.phones", "phone-symbolic"),
    tab("disk", "set3.tab.disk", "drive-harddisk-symbolic"),
    tab("password", "set3.tab.password", "dialog-password-symbolic"),
    tab(
        "notes",
        "set3.tab.notes",
        "preferences-system-notifications-symbolic",
    ),
];

const COMPUTER: &[Tab] = &[
    tab("network", "set3.tab.network", "network-wireless-symbolic"),
    tab("display", "set3.tab.display", "video-display-symbolic"),
    tab(
        "time",
        "set3.tab.time",
        "preferences-desktop-locale-symbolic",
    ),
    tab("about", "set3.tab.about", "help-about-symbolic"),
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
        label_key: "set3.group.photos",
        tabs: PHOTOS,
    },
    Group {
        label_key: "set3.group.computer",
        tabs: COMPUTER,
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
        "backup" | "disks" => "disk",
        "power" | "sound" | "screen" => "display",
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Texts;

    #[test]
    fn nine_tabs_and_the_familys_own_first() {
        let ids: Vec<Vec<&str>> = groups()
            .iter()
            .map(|g| g.tabs.iter().map(|t| t.id).collect())
            .collect();
        assert_eq!(
            ids,
            [
                vec!["phones", "disk", "password", "notes"],
                vec!["network", "display", "time", "about"],
                vec!["advanced"],
            ]
        );
        assert_eq!(tabs().count(), 9);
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
    fn the_old_tabs_open_where_their_rows_are_now() {
        assert_eq!(open("disks").id, "disk");
        assert_eq!(open("power").id, "display");
        assert_eq!(open("sound").id, "display");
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
