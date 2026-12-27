// SPDX-License-Identifier: AGPL-3.0-or-later
//! Keyboard layouts (demo 0.28 `kbRows()`, ADR 0059): what Settings > Time
//! and language, the top bar and the password fields show, without GTK.
//! alpd holds the list and checks every change.

use serde_json::{Value, json};

use crate::set::has;

/// One layout, as alpd names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub id: String,
    pub name: String,
    pub short: String,
}

/// The switch keys: alpd's name and the text people see (the demo's list).
pub const SWITCHES: [(&str, &str); 3] = [
    ("alt_shift", "Alt + Shift"),
    ("ctrl_shift", "Ctrl + Shift"),
    ("super_space", "Super + Space"),
];

/// The layouts in use, from `state.keyboard`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Chosen {
    pub layouts: Vec<Layout>,
    pub switch: String,
    /// Seconds left of a change that waits for the password.
    pub pending: Option<u64>,
}

fn list(v: &Value) -> Vec<Layout> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| {
            // Without its words the layout still counts: its place in the
            // list says which one is on, and the list is sent back whole.
            let id = l["id"].as_str()?;
            let words = |k: &str| l[k].as_str().unwrap_or(id).to_string();
            Some(Layout {
                id: id.to_string(),
                name: words("name"),
                short: words("short"),
            })
        })
        .collect()
}

pub fn offered(w: &Value) -> bool {
    has(w, "keyboard_layouts")
}

impl Chosen {
    pub fn from_state(w: &Value) -> Self {
        if !offered(w) {
            return Self::default();
        }
        let k = &w["keyboard"];
        Chosen {
            layouts: list(&k["names"]),
            switch: k["switch"].as_str().unwrap_or("alt_shift").to_string(),
            pending: k["pending"].as_u64(),
        }
    }

    pub fn has(&self, id: &str) -> bool {
        self.layouts.iter().any(|l| l.id == id)
    }

    /// The body of `POST keyboard` with `id` added at the end, or taken
    /// away when it is there (the demo's list does both).
    pub fn toggled(&self, id: &str) -> Value {
        let mut ids: Vec<&str> = self.layouts.iter().map(|l| l.id.as_str()).collect();
        if self.has(id) {
            ids.retain(|x| *x != id);
        } else {
            ids.push(id);
        }
        json!({"layouts": ids, "switch": self.switch})
    }

    /// The body of `POST keyboard` with other switch keys.
    pub fn with_switch(&self, switch: &str) -> Value {
        let ids: Vec<&str> = self.layouts.iter().map(|l| l.id.as_str()).collect();
        json!({"layouts": ids, "switch": switch})
    }

    /// The layout in use when the keyboard says it is on number `index`.
    pub fn active(&self, index: usize) -> Option<&Layout> {
        self.layouts.get(index).or_else(|| self.layouts.first())
    }
}

/// `GET keyboard`: every layout offered, and the most at once.
pub fn choices(v: &Value) -> (Vec<Layout>, usize) {
    (
        list(&v["offered"]),
        v["most"]
            .as_u64()
            .and_then(|n| n.try_into().ok())
            .unwrap_or(3),
    )
}

/// The search field: any part of the name, whatever the case.
pub fn matches(l: &Layout, typed: &str) -> bool {
    let t = typed.trim().to_lowercase();
    t.is_empty() || l.name.to_lowercase().contains(&t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> Value {
        json!({"features": ["keyboard_layouts"], "keyboard": {
            "layouts": ["us", "il"], "switch": "ctrl_shift", "pending": null,
            "names": [{"id": "us", "name": "English (US)", "short": "EN"},
                      {"id": "il", "name": "Hebrew", "short": "HE"}]}})
    }

    #[test]
    fn the_state_and_the_layout_in_use() {
        let c = Chosen::from_state(&state());
        assert_eq!(c.layouts.len(), 2);
        assert_eq!(c.active(1).unwrap().short, "HE");
        // A keyboard that says something else: the first one, no crash.
        assert_eq!(c.active(7).unwrap().short, "EN");
        assert_eq!(Chosen::default().active(0), None);
        assert_eq!(Chosen::from_state(&json!({})), Chosen::default());
        let mut w = state();
        w["keyboard"]["pending"] = json!(88);
        assert_eq!(Chosen::from_state(&w).pending, Some(88));
        w["features"] = json!([]);
        assert_eq!(Chosen::from_state(&w), Chosen::default());
    }

    #[test]
    fn a_click_adds_at_the_end_or_takes_away() {
        let c = Chosen::from_state(&state());
        assert_eq!(
            c.toggled("ru"),
            json!({"layouts": ["us", "il", "ru"], "switch": "ctrl_shift"})
        );
        assert_eq!(
            c.toggled("us"),
            json!({"layouts": ["il"], "switch": "ctrl_shift"})
        );
        assert_eq!(
            c.with_switch("alt_shift"),
            json!({"layouts": ["us", "il"], "switch": "alt_shift"})
        );
    }

    #[test]
    fn searching_by_a_part_of_the_name() {
        let v = json!({"most": 3, "offered": [
            {"id": "us", "name": "English (US)", "short": "EN"},
            {"id": "gb", "name": "English (UK)", "short": "UK"},
            {"id": "il", "name": "Hebrew", "short": "HE"}]});
        let (all, most) = choices(&v);
        assert_eq!((all.len(), most), (3, 3));
        let find = |t: &str| all.iter().filter(|l| matches(l, t)).count();
        assert_eq!(find(" ENGL "), 2);
        assert_eq!(find("heb"), 1);
        assert_eq!(find(""), 3);
        assert_eq!(find("zz"), 0);
    }
}
