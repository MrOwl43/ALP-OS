// SPDX-License-Identifier: AGPL-3.0-or-later
//! The status window on the left of Home (demo 0.36 `bubbleHtml`), kept
//! apart from GTK so it can be tested: whether it is on, which information
//! items stand in it instead of on Home (Settings > Display), the latest
//! messages with how long ago they came, and the green dot when something
//! new arrives.

use serde_json::Value;

use crate::set::Msg;

/// The information items (`prefs.info_window`, alpd `INFO_ITEMS`), in the
/// order the status window lists them.
pub const ITEMS: [&str; 3] = ["system", "network", "disks"];

/// How many messages the window lists (demo: four).
pub const SHOWN: usize = 4;

/// What Settings > Display chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    /// The status window is on (on when alpd does not say).
    pub on: bool,
    /// The items from [`ITEMS`] shown in the window, not on Home.
    pub window: Vec<&'static str>,
}

impl Placement {
    pub fn from_state(w: &Value) -> Self {
        let p = &w["prefs"];
        let listed: Vec<&str> = p["info_window"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        Placement {
            on: p["status_window"].as_bool().unwrap_or(true),
            window: ITEMS
                .iter()
                .filter(|i| listed.contains(i))
                .copied()
                .collect(),
        }
    }

    /// `item` stands in the status window (and not on Home). With the
    /// window off every item stays on Home.
    pub fn in_window(&self, item: &str) -> bool {
        self.on && self.window.contains(&item)
    }

    /// The list for `info_window` after `item` moved to the window
    /// (`true`) or to Home.
    pub fn moved(&self, item: &'static str, to_window: bool) -> Vec<&'static str> {
        ITEMS
            .iter()
            .filter(|i| {
                if **i == item {
                    to_window
                } else {
                    self.window.contains(i)
                }
            })
            .copied()
            .collect()
    }
}

/// The information item a Home information tile shows, by its title key.
pub fn item_of_tile(title_key: &str) -> Option<&'static str> {
    match title_key {
        "home3.system.title" => Some("system"),
        "home3.network.title" => Some("network"),
        "home3.disks.title" => Some("disks"),
        _ => None,
    }
}

/// "just now", "2 min ago", "1 h ago" (demo `ago`): a text key and its
/// number.
pub fn ago(now: u64, then: u64) -> (&'static str, u64) {
    let mins = (now.saturating_sub(then) as f64 / 60.0).round() as u64;
    if mins < 1 {
        ("status.ago.now", 0)
    } else if mins < 60 {
        ("status.ago.min", mins)
    } else {
        ("status.ago.hours", (mins as f64 / 60.0).round() as u64)
    }
}

/// The newest messages, newest first (the list is kept newest first).
pub fn latest(list: &[Msg]) -> Vec<&Msg> {
    list.iter().take(SHOWN).collect()
}

/// The green dot: something arrived since the person last looked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct News {
    /// The newest message's id when the person last looked; `None` before
    /// the first list (what is there at start is not new).
    seen: Option<String>,
    started: bool,
    /// The window is minimised to its round button.
    pub minimised: bool,
}

impl News {
    /// The message list changed; `top` is the newest message's id.
    pub fn update(&mut self, top: Option<&str>) {
        if !self.started {
            self.started = true;
            self.seen = top.map(str::to_string);
        }
    }

    /// Something arrived after the last look: a dot on the round button,
    /// and on the newest line while the window is open.
    pub fn fresh(&self, top: Option<&str>) -> bool {
        self.started && top.is_some() && top != self.seen.as_deref()
    }

    /// The − button, or the round button: opening the window is a look.
    pub fn toggle(&mut self, top: Option<&str>) {
        self.minimised = !self.minimised;
        if !self.minimised {
            self.seen = top.map(str::to_string);
        }
    }
}

/// Every text key this module names (checked against en.json).
pub const KEYS: [&str; 14] = [
    "status.min",
    "status.min.name",
    "status.open",
    "status.none",
    "status.ago.now",
    "status.ago.min",
    "status.ago.hours",
    "status.cpu",
    "status.cpu.v",
    "status.cpu.n",
    "status.net",
    "status.disk",
    "status.disk.v",
    "disp.status.window",
];

/// How Home shares the screen with the status window, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    /// Kept free on the left.
    pub start: i32,
    /// Kept free on the right, so that the tiles stand in the middle.
    pub end: i32,
    /// No room for the window beside the tiles: it starts as its round
    /// button, and lies over them when opened.
    pub tight: bool,
}

/// `screen`: the screen's width; `scale`: the text size (1.0 = 100%).
pub fn room(screen: i32, scale: f64) -> Room {
    /// The window and its edge; the round button and its edges; what Home
    /// takes at most, and what it needs.
    const WINDOW: f64 = 176.0;
    const BUTTON: f64 = 62.0;
    const MOST: f64 = 1000.0;
    const LEAST: f64 = 440.0;
    let width = f64::from(screen) / scale;
    let tight = width - WINDOW < LEAST;
    let start = if tight { BUTTON } else { WINDOW };
    let end = (width - start - MOST).clamp(0.0, start);
    let px = |v: f64| (v * scale).round() as i32;
    Room {
        start: px(start),
        end: px(end),
        tight,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Texts;
    use crate::set::Lv;
    use serde_json::json;

    #[test]
    fn the_tiles_keep_the_room_they_need() {
        let r = |w, s| {
            let r = room(w, s);
            (r.start, r.end, r.tight)
        };
        assert_eq!(r(1920, 1.0), (176, 176, false));
        assert_eq!(r(1366, 1.0), (176, 176, false));
        assert_eq!(r(1366, 1.5), (264, 0, false));
        assert_eq!(r(1366, 2.0), (352, 0, false));
        assert_eq!(r(1024, 1.75), (109, 0, true));
    }

    #[test]
    fn on_by_default_and_items_in_order() {
        let p = Placement::from_state(&json!({}));
        assert_eq!(
            p,
            Placement {
                on: true,
                window: vec![]
            }
        );
        let p = Placement::from_state(
            &json!({"prefs": {"status_window": true, "info_window": ["disks", "cpu", "system"]}}),
        );
        assert_eq!(p.window, ["system", "disks"]);
        assert!(p.in_window("disks") && !p.in_window("network"));
        assert_eq!(p.moved("network", true), ["system", "network", "disks"]);
        assert_eq!(p.moved("system", false), ["disks"]);
    }

    #[test]
    fn with_the_window_off_everything_is_on_home() {
        let p = Placement::from_state(
            &json!({"prefs": {"status_window": false, "info_window": ["system"]}}),
        );
        assert!(!p.on && !p.in_window("system"));
    }

    #[test]
    fn tiles_and_items() {
        assert_eq!(item_of_tile("home3.network.title"), Some("network"));
        assert_eq!(item_of_tile("home3.files.title"), None);
    }

    #[test]
    fn how_long_ago() {
        assert_eq!(ago(1000, 1000), ("status.ago.now", 0));
        assert_eq!(ago(1000, 2000), ("status.ago.now", 0));
        assert_eq!(ago(1000 + 120, 1000), ("status.ago.min", 2));
        assert_eq!(ago(1000 + 3600, 1000), ("status.ago.hours", 1));
        assert_eq!(ago(1000 + 5 * 3600, 1000), ("status.ago.hours", 5));
    }

    #[test]
    fn four_newest() {
        let list: Vec<Msg> = (0..6)
            .map(|i| Msg::new(&i.to_string(), Lv::Info, "x"))
            .collect();
        let ids: Vec<&str> = latest(&list).iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["0", "1", "2", "3"]);
    }

    #[test]
    fn the_dot_shows_what_came_after_the_last_look() {
        let mut n = News::default();
        assert!(!n.fresh(Some("a")));
        n.update(Some("a"));
        assert!(!n.fresh(Some("a")), "what is there at start is not new");
        n.toggle(Some("a"));
        assert!(n.minimised);
        n.update(Some("b"));
        assert!(n.fresh(Some("b")));
        n.toggle(Some("b"));
        assert!(!n.minimised && !n.fresh(Some("b")), "opening is a look");
        let mut e = News::default();
        e.update(None);
        assert!(e.fresh(Some("x")) && !e.fresh(None));
    }

    #[test]
    fn every_key_exists_in_the_english_texts() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        for k in KEYS {
            assert!(t.get(k).is_some(), "missing text {k}");
        }
    }
}
