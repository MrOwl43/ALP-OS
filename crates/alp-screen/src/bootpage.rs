// SPDX-License-Identifier: AGPL-3.0-or-later
//! The page the screen shows before alpd has answered once (owner, 0.2.92:
//! after "Start over" and the restart the sign-in page flashed, then setup
//! began). The screen cannot know yet whether this computer is set up, locked
//! or still in first setup, so it shows a neutral page (only the wallpaper,
//! the same one every page sits on) instead of guessing the sign-in page.

/// Name of the neutral page in the page stack.
pub const WAIT: &str = "wait";

/// What alpd's first answer says this computer needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum First {
    /// No answer yet (alpd is still starting, or does not answer).
    Wait,
    /// First setup (also right after "Start over").
    Setup,
    /// Set up and locked: the sign-in page.
    SignIn,
    /// Set up and open.
    Home,
}

/// The first page from alpd's state. `None` is "no answer yet": never the
/// sign-in page then.
pub fn first(state: Option<&serde_json::Value>) -> First {
    let Some(w) = state else {
        return First::Wait;
    };
    match w["lock"]["state"].as_str() {
        Some("setup") => First::Setup,
        Some("open") => First::Home,
        Some(_) => First::SignIn,
        // An answer without a lock state is not a reason to show the
        // sign-in page either.
        None => First::Wait,
    }
}

/// Pages the home page may replace: the neutral page, the sign-in page and
/// the photo frame.
pub fn covers_home(page: Option<&str>) -> bool {
    matches!(page, Some(WAIT | "lock" | "saver"))
}

/// Name of the Where page ("Where should your photos be kept?") in the
/// page stack.
pub const WHERE: &str = "where";

/// Setup is over (alpd gives no setup step) while the home page is due:
/// the pages [`covers_home`] names, and the first setup's Where page too
/// (laptop report 0.2.93: "Set up later" there was sent and kept, but the
/// page stayed, so the button seemed to do nothing). Opened from Settings
/// (`where_from_settings`) the Where page stays until the person leaves it.
pub fn setup_over_covers(page: Option<&str>, where_from_settings: bool) -> bool {
    covers_home(page) || (page == Some(WHERE) && !where_from_settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn no_answer_is_the_neutral_page_not_the_sign_in() {
        assert_eq!(first(None), First::Wait);
    }

    #[test]
    fn first_setup_goes_straight_to_setup() {
        let w = json!({"lock": {"state": "setup"}});
        assert_eq!(first(Some(&w)), First::Setup);
    }

    #[test]
    fn a_set_up_computer_gets_its_own_page() {
        assert_eq!(
            first(Some(&json!({"lock": {"state": "locked"}}))),
            First::SignIn
        );
        assert_eq!(
            first(Some(&json!({"lock": {"state": "open"}}))),
            First::Home
        );
    }

    #[test]
    fn an_answer_without_a_lock_state_keeps_waiting() {
        assert_eq!(first(Some(&json!({}))), First::Wait);
    }

    #[test]
    fn the_neutral_page_gives_way_to_home() {
        assert!(covers_home(Some(WAIT)));
        assert!(covers_home(Some("lock")));
        assert!(!covers_home(Some("settings")));
        assert!(!covers_home(None));
    }

    #[test]
    fn setup_over_leaves_the_setup_where_page_for_home() {
        // "Set up later" on the Where page after the password: setup ends.
        assert!(setup_over_covers(Some(WHERE), false));
        // Opened from Settings: it stays until the person leaves it.
        assert!(!setup_over_covers(Some(WHERE), true));
        assert!(setup_over_covers(Some("lock"), true));
        assert!(!setup_over_covers(Some("settings"), false));
    }
}
