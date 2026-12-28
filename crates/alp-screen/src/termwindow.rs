// SPDX-License-Identifier: AGPL-3.0-or-later
//! The terminal window's logic (ADR 0047): which terminal it is, how the
//! pseudo-terminal's number is read, and where the window may be moved.
//! The window itself (VTE in a panel over the screen) is `termwin.rs` in
//! the GTK app.

use serde_json::Value;

/// The two terminals on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Ctrl+Alt+Shift+T: the maintenance terminal, `admin` with sudo.
    Admin,
    /// Settings > Advanced > Terminal: the limited user `alp-user`.
    User,
}

impl Kind {
    /// alpd's route that starts a session (`{password, pts}`).
    pub fn start_route(self) -> &'static str {
        match self {
            Kind::Admin => "live/admin-shell/start",
            Kind::User => "live/user-shell/start",
        }
    }

    pub fn stop_route(self) -> &'static str {
        match self {
            Kind::Admin => "live/admin-shell/stop",
            Kind::User => "live/user-shell/stop",
        }
    }

    /// The session's entry in alpd's state.
    pub fn state_key(self) -> &'static str {
        match self {
            Kind::Admin => "admin_shell",
            Kind::User => "user_shell",
        }
    }

    /// The window's title text key.
    pub fn title_key(self) -> &'static str {
        match self {
            Kind::Admin => "adminsh.title",
            Kind::User => "set.term",
        }
    }
}

/// alpd says the session runs.
pub fn running(state: &Value, kind: Kind) -> bool {
    state[kind.state_key()]["state"].as_str() == Some("running")
}

/// alpd says the session is off (not just missing from the state).
pub fn off(state: &Value, kind: Kind) -> bool {
    state[kind.state_key()]["state"].as_str() == Some("off")
}

/// The archive is open for the Settings terminal (its home is bound).
pub fn user_archive_open(state: &Value) -> bool {
    state["user_shell"]["archive"].as_bool() == Some(true)
}

/// The Terminal home's use and size limit (ADR 0047), as `("1.2 GB",
/// "40 GB")`, while alpd says the home is there.
pub fn user_space(state: &Value) -> Option<(String, String)> {
    let s = &state["user_shell"]["space"];
    let (used, limit) = (s["used"].as_u64()?, s["limit"].as_u64()?);
    Some((space_size(used), space_size(limit)))
}

/// Decimal units like the rest of the screen, one decimal below 10 GB
/// (a new home holds megabytes, not whole gigabytes).
fn space_size(b: u64) -> String {
    if (1..100_000_000).contains(&b) {
        // "0 GB" is nothing at all.
        crate::set::file_size(b)
    } else if b < 10_000_000_000 {
        let g = format!("{:.1}", b as f64 / 1e9);
        format!("{} GB", g.strip_suffix(".0").unwrap_or(&g))
    } else {
        crate::model::home::size(b)
    }
}

/// The pty's number from `/proc/self/fdinfo/<fd>` of its master: the
/// kernel's `tty-index:` line (drivers/tty/pty.c, `pty_show_fdinfo`).
pub fn tty_index(fdinfo: &str) -> Option<u32> {
    fdinfo.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        (k.trim() == "tty-index").then(|| v.trim().parse().ok())?
    })
}

/// The window's top-left corner after a drag, kept inside the screen so
/// its title bar can always be reached again (`size` is the window's,
/// `area` the screen's).
pub fn clamp_position(want: (i32, i32), size: (i32, i32), area: (i32, i32)) -> (i32, i32) {
    let max_x = (area.0 - size.0).max(0);
    let max_y = (area.1 - size.1).max(0);
    (want.0.clamp(0, max_x), want.1.clamp(0, max_y))
}

/// Where a new window opens: centred, a little above the middle.
pub fn first_position(size: (i32, i32), area: (i32, i32)) -> (i32, i32) {
    clamp_position(((area.0 - size.0) / 2, (area.1 - size.1) / 3), size, area)
}

/// The window's size on a screen of `area`: most of it, never more than
/// 1000 x 620 (a 1280 x 800 laptop screen keeps the top bar visible).
pub fn window_size(area: (i32, i32)) -> (i32, i32) {
    let w = (area.0 * 85 / 100).clamp(320, 1000);
    let h = (area.1 * 75 / 100).clamp(240, 620);
    (w, h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_pty_number_comes_from_fdinfo() {
        let info = "pos:\t0\nflags:\t02100002\nmnt_id:\t26\nino:\t2\ntty-index:\t7\n";
        assert_eq!(tty_index(info), Some(7));
        assert_eq!(tty_index("pos:\t0\nflags:\t02\n"), None);
        assert_eq!(tty_index("tty-index:\tx\n"), None);
        assert_eq!(tty_index("tty-index:\t-1\n"), None);
    }

    #[test]
    fn the_window_stays_on_the_screen() {
        let size = (1000, 620);
        let area = (1280, 800);
        assert_eq!(clamp_position((100, 50), size, area), (100, 50));
        assert_eq!(clamp_position((-40, -10), size, area), (0, 0));
        assert_eq!(clamp_position((900, 700), size, area), (280, 180));
        // A screen smaller than the window: the corner stays at 0,0.
        assert_eq!(clamp_position((50, 50), size, (800, 600)), (0, 0));
        assert_eq!(first_position(size, area), (140, 60));
    }

    #[test]
    fn the_window_fits_small_and_large_screens() {
        assert_eq!(window_size((1280, 800)), (1000, 600));
        assert_eq!(window_size((1920, 1080)), (1000, 620));
        assert_eq!(window_size((1024, 600)), (870, 450));
        let (w, h) = window_size((300, 200));
        assert!(w >= 320 && h >= 240);
    }

    #[test]
    fn routes_and_state_per_terminal() {
        assert_eq!(Kind::Admin.start_route(), "live/admin-shell/start");
        assert_eq!(Kind::User.stop_route(), "live/user-shell/stop");
        let st = json!({"admin_shell": {"state": "running"}, "user_shell": {"state": "off", "archive": true}});
        assert!(running(&st, Kind::Admin));
        assert!(!running(&st, Kind::User));
        assert!(off(&st, Kind::User));
        assert!(!off(&json!({}), Kind::Admin));
        assert!(user_archive_open(&st));
        assert!(!user_archive_open(&json!({"user_shell": {"state": "off"}})));
        let st = json!({"user_shell": {"archive": true, "space": {"used": 1_234_000_000u64, "limit": 40_000_000_000u64}}});
        assert_eq!(user_space(&st), Some(("1.2 GB".into(), "40 GB".into())));
        let st = json!({"user_shell": {"space": {"used": 0, "limit": 4_294_967_296u64}}});
        assert_eq!(user_space(&st), Some(("0 GB".into(), "4.3 GB".into())));
        assert_eq!(user_space(&json!({"user_shell": {"space": null}})), None);
    }
}
