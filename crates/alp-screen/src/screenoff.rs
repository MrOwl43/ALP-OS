// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Turn the screen off after" (demo 0.28, Settings > Power; ADR 0059):
//! which times are offered and when the screen may turn off, without GTK.
//! swayidle watches for use, `/usr/lib/alp/alp-screen-power` turns the
//! screen off and on.

use std::time::Duration;

use serde_json::Value;

use crate::set::has;

pub const SWAYIDLE: &str = "/usr/bin/swayidle";
pub const HELPER: &str = "/usr/lib/alp/alp-screen-power";
/// While this file is in the screen's runtime folder, the screen is off.
pub const OFF_LIST: &str = "screen-off";

/// While the screen is off every key and click also asks [`HELPER`] to turn
/// it on, in case swayidle does not (review 2026-12-25, R1); so often.
pub const WAKE_EVERY: Duration = Duration::from_secs(3);

/// Is another try due, `since` the last one?
pub fn wake_due(since: Option<Duration>) -> bool {
    since.is_none_or(|t| t >= WAKE_EVERY)
}

/// The choices in seconds, as the demo lists them; 0: never.
pub const CHOICES: [u64; 4] = [300, 600, 1800, 0];

/// The computer can turn its screen off (alpd's feature `screen_off`).
pub fn offered(w: &Value) -> bool {
    has(w, "screen_off")
}

/// The time chosen, in seconds (0: never).
pub fn chosen(w: &Value) -> u64 {
    w["prefs"]["screen_off_seconds"].as_u64().unwrap_or(0)
}

/// The list entry for a time.
pub fn index(secs: u64) -> usize {
    CHOICES.iter().position(|c| *c == secs).unwrap_or(0)
}

/// Seconds without use before the screen turns off now; 0: it stays on.
/// During setup it stays on, so a long step never looks like a computer
/// that stopped. With the photo frame on (`saver`), the photos come first
/// and the time counts from there: else they would never show.
pub fn seconds(w: &Value, saver: bool) -> u64 {
    if !offered(w)
        || w["lock"]["state"] == "setup"
        || w["setup"]["finished"].as_bool() != Some(true)
        || !w["power"]["job"].is_null()
    {
        return 0;
    }
    match chosen(w) {
        0 => 0,
        n if saver => n.saturating_add(w["console"]["idle_lock_seconds"].as_u64().unwrap_or(300)),
        n => n,
    }
}

/// swayidle's arguments (`-C /dev/null`: no settings file of its own).
pub fn args(secs: u64) -> Vec<String> {
    vec![
        "-C".into(),
        "/dev/null".into(),
        "timeout".into(),
        secs.to_string(),
        format!("{HELPER} off"),
        "resume".into(),
        format!("{HELPER} on"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn state() -> Value {
        json!({"features": ["screen_off"], "lock": {"state": "open"},
               "setup": {"finished": true}, "power": {"job": null},
               "console": {"idle_lock_seconds": 900},
               "prefs": {"screen_off_seconds": 600}})
    }

    #[test]
    fn the_chosen_time_and_never() {
        let mut w = state();
        assert_eq!(seconds(&w, false), 600);
        w["prefs"]["screen_off_seconds"] = json!(0);
        assert_eq!(seconds(&w, false), 0);
        assert_eq!(seconds(&w, true), 0, "never stays never");
        // Also while the console is locked: most of the day.
        w = state();
        w["console"]["state"] = json!("locked");
        w["lock"]["state"] = json!("locked");
        assert_eq!(seconds(&w, false), 600);
    }

    #[test]
    fn the_photo_frame_shows_before_the_screen_turns_off() {
        assert_eq!(seconds(&state(), true), 900 + 600);
    }

    #[test]
    fn it_stays_on_in_setup_while_restarting_and_without_the_tools() {
        let mut w = state();
        w["lock"]["state"] = json!("setup");
        assert_eq!(seconds(&w, false), 0);
        w = state();
        w["setup"]["finished"] = json!(false);
        assert_eq!(seconds(&w, false), 0);
        w = state();
        w["power"]["job"] = json!({"id": "power.restart"});
        assert_eq!(seconds(&w, false), 0);
        w = state();
        w["features"] = json!([]);
        assert_eq!(seconds(&w, false), 0);
        assert_eq!(seconds(&json!({}), false), 0);
    }

    #[test]
    fn a_swallowed_key_wakes_the_screen_but_not_with_every_letter() {
        assert!(wake_due(None));
        assert!(!wake_due(Some(Duration::from_millis(200))));
        assert!(wake_due(Some(WAKE_EVERY)));
    }

    #[test]
    fn choices_and_arguments() {
        assert_eq!(index(300), 0);
        assert_eq!(index(0), 3);
        assert_eq!(index(77), 0);
        let a = args(600);
        assert_eq!(
            a[2..5],
            ["timeout", "600", "/usr/lib/alp/alp-screen-power off"]
        );
        assert_eq!(a[6], "/usr/lib/alp/alp-screen-power on");
    }
}
