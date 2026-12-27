// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Advanced > Scheduled restart (ADR 0053): the choice as the
//! screen shows it, read from `state.prefs.reboot_schedule` and sent back
//! in `POST prefs`. alpd checks every value again.

use serde_json::{Value, json};

/// The "Repeat" choices, in the list's order.
pub const KINDS: [&str; 5] = ["off", "day", "week", "month", "once"];
/// Weekdays, in the list's order (alpd's names).
pub const WEEKDAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Index into [`KINDS`].
    pub kind: usize,
    pub hour: u32,
    pub minute: u32,
    /// Index into [`WEEKDAYS`].
    pub weekday: usize,
    /// 1 to 28.
    pub day: u32,
    /// `YYYY-MM-DD` as typed.
    pub date: String,
}

impl Default for Plan {
    /// Off; when turned on: 03:00 on Sunday, the 1st of the month.
    fn default() -> Self {
        Self {
            kind: 0,
            hour: 3,
            minute: 0,
            weekday: 6,
            day: 1,
            date: String::new(),
        }
    }
}

impl Plan {
    pub fn from_state(w: &Value) -> Self {
        let r = &w["prefs"]["reboot_schedule"];
        let mut p = Self {
            kind: r["every"]
                .as_str()
                .and_then(|e| KINDS.iter().position(|k| *k == e))
                .unwrap_or(0),
            ..Self::default()
        };
        if let Some((h, m)) = r["time"].as_str().and_then(|t| t.split_once(':')) {
            // Both or none: half a time is another time.
            if let (Ok(h @ 0..=23), Ok(m @ 0..=59)) = (h.parse(), m.parse()) {
                (p.hour, p.minute) = (h, m);
            }
        }
        if let Some(i) = r["weekday"]
            .as_str()
            .and_then(|d| WEEKDAYS.iter().position(|w| *w == d))
        {
            p.weekday = i;
        }
        if let Some(d @ 1..=31) = r["day"].as_u64() {
            p.day = d as u32;
        }
        if let Some(d) = r["date"].as_str() {
            p.date = d.to_string();
        }
        p
    }

    /// The `reboot_schedule` value for `POST prefs`.
    pub fn body(&self) -> Value {
        let every = KINDS.get(self.kind).copied().unwrap_or("off");
        let time = format!("{:02}:{:02}", self.hour, self.minute);
        match every {
            "day" => json!({"every": "day", "time": time}),
            "week" => json!({"every": "week", "time": time,
                "weekday": WEEKDAYS.get(self.weekday).copied().unwrap_or("sun")}),
            "month" => json!({"every": "month", "time": time, "day": self.day}),
            "once" => json!({"every": "once", "time": time, "date": self.date.trim()}),
            _ => json!({"every": "off"}),
        }
    }

    /// Which rows show: (weekday, day of the month, date, time).
    pub fn rows(&self) -> (bool, bool, bool, bool) {
        let k = KINDS.get(self.kind).copied().unwrap_or("off");
        (k == "week", k == "month", k == "once", k != "off")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_when_alpd_says_nothing() {
        let p = Plan::from_state(&json!({}));
        assert_eq!(p, Plan::default());
        assert_eq!(p.body(), json!({"every": "off"}));
        assert_eq!(p.rows(), (false, false, false, false));
    }

    #[test]
    fn each_kind_reads_and_sends_back_the_same() {
        for r in [
            json!({"every": "day", "time": "03:00"}),
            json!({"every": "week", "time": "04:30", "weekday": "wed"}),
            json!({"every": "month", "time": "23:59", "day": 28}),
            json!({"every": "once", "time": "00:05", "date": "2027-01-02"}),
        ] {
            let p = Plan::from_state(&json!({"prefs": {"reboot_schedule": r}}));
            assert_eq!(p.body(), r);
        }
        let p = Plan::from_state(&json!({"prefs": {"reboot_schedule":
            {"every": "week", "time": "04:30", "weekday": "wed"}}}));
        assert_eq!(p.rows(), (true, false, false, true));
        assert_eq!(p.weekday, 2);
    }
}
