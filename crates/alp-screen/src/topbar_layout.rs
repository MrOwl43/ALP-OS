// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the top bar shows on each page (demo 0.70), kept apart from GTK so it
//! can be tested: power on the left on every page; on setup pages the
//! setup's progress (four bars and the act's name) in the middle and only
//! the battery and the light/dark switch on the right; on app pages the
//! clock in the middle, and the bell, the light/dark switch, keyboard layout
//! (only with more than one), network, battery (only with one) and Settings
//! on the right.

/// The four acts of the first setup (demo `ACTN`), as text keys.
pub const ACT_KEYS: [&str; 4] = ["act.hello", "act.decide", "act.make", "act.connect"];

/// The setup act (1 to 4) a page belongs to (demo `ACT`), by the stack's
/// page name; `None` for a page outside the first setup.
pub fn act_of(page: &str) -> Option<u8> {
    Some(match page {
        "plan-welcome" | "plan-run" | "start-options" | "start-network" | "start-zone" => 1,
        "plan-manual" | "plan-yours" | "plan-disks" | "plan-second" | "plan-best"
        | "setup-password" | "setup-lock" | "setup-restore" => 2,
        "setup-attention" | "setup-ready" | "setup-making" | "setup-recovery" | "setup-confirm"
        | "delete-stop" | "setup-restoring" | "setup-restored" | "setup-restorefail"
        | "setup-rpw" => 3,
        "setup-phone" | "setup-installed" | "setup-home" | "pair-choose" | "pair-qr"
        | "pair-password" | "pair-immich" | "pair-approve" => 4,
        _ => return None,
    })
}

/// One thing on the right of the top bar, in the demo's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Theme,
    Bell,
    Keyboard,
    Network,
    Battery,
    Settings,
    Home,
}

/// What a page's top bar shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// The setup's act in the middle (setup pages); else the clock.
    pub act: Option<u8>,
    /// The right side, left to right.
    pub right: Vec<Item>,
}

/// The layout for a page. `setup`: the first setup is on; `layouts`: the
/// number of keyboard layouts; `battery`: the computer has one.
pub fn layout(page: &str, setup: bool, layouts: usize, battery: bool) -> Layout {
    let act = if setup { act_of(page) } else { None };
    let mut right = Vec::new();
    if act.is_some() || setup {
        if battery {
            right.push(Item::Battery);
        }
        right.push(Item::Theme);
        return Layout { act, right };
    }
    right.push(Item::Bell);
    right.push(Item::Theme);
    if layouts > 1 {
        right.push(Item::Keyboard);
    }
    right.push(Item::Network);
    if battery {
        right.push(Item::Battery);
    }
    // A page has no button that leads to itself.
    if page != "settings" {
        right.push(Item::Settings);
    }
    if page != "home" {
        right.push(Item::Home);
    }
    Layout { act: None, right }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_pages_show_the_act_battery_and_theme_only() {
        let l = layout("setup-password", true, 2, true);
        assert_eq!(l.act, Some(2));
        assert_eq!(l.right, vec![Item::Battery, Item::Theme]);
        assert_eq!(
            layout("plan-welcome", true, 1, false).right,
            vec![Item::Theme]
        );
    }

    #[test]
    fn app_pages_follow_the_demo_order() {
        let l = layout("home", false, 1, false);
        assert!(l.act.is_none());
        assert_eq!(
            l.right,
            vec![Item::Bell, Item::Theme, Item::Network, Item::Settings]
        );
        assert_eq!(
            layout("settings", false, 2, true).right,
            vec![
                Item::Bell,
                Item::Theme,
                Item::Keyboard,
                Item::Network,
                Item::Battery,
                Item::Home
            ]
        );
        assert!(
            layout("notes", false, 1, false)
                .right
                .ends_with(&[Item::Settings, Item::Home])
        );
    }

    #[test]
    fn acts_match_the_demo() {
        for (p, a) in [
            ("plan-welcome", 1),
            ("plan-run", 1),
            ("start-zone", 1),
            ("plan-manual", 2),
            ("plan-yours", 2),
            ("setup-lock", 2),
            ("setup-restore", 2),
            ("setup-ready", 3),
            ("setup-attention", 3),
            ("setup-making", 3),
            ("setup-rpw", 3),
            ("setup-phone", 4),
            ("setup-home", 4),
        ] {
            assert_eq!(act_of(p), Some(a), "{p}");
        }
        assert_eq!(act_of("home"), None);
        assert_eq!(ACT_KEYS.len(), 4);
        // The same page after setup is an app page: no act.
        assert_eq!(layout("plan-yours", false, 1, false).act, None);
    }
}
