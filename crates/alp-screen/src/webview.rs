// SPDX-License-Identifier: AGPL-3.0-or-later
//! Web pages (Photos, Terminal) in their own process (field report 0.2.86:
//! opening Photos a second time, or the Terminal, took the whole screen
//! down; docs/research/screen-webview-crash.md).
//!
//! WebKitGTK ends the program that hosts it when one of its helper
//! processes cannot start (`g_error` in its process launcher, WebKitGTK
//! 2.48 to 2.52), and a fault in its drawing can do the same. So the main
//! screen never loads WebKit pages itself: it starts `alp-screen --web
//! <kind>`, a second window that cage shows on top. When that window ends,
//! for any reason, the main screen is still there.
//!
//! This module is the logic both sides share (no GTK): the hand-over of
//! the address and the session on stdin (never on the command line, where
//! any local user could read it), how an ending is read, and the settings
//! of the safe drawing mode used after a crash.

use crate::model::gallery;
use crate::set;

/// The command-line switch of the web window.
pub const ARG: &str = "--web";
/// Added after a crash: draw without the graphics chip.
pub const SAFE_ARG: &str = "--safe";

/// WebKitGTK settings for the safe drawing mode (checked against the
/// WebKitGTK sources, `AcceleratedBackingStore.cpp` and
/// `WebProcessGLib.cpp`: frames go through shared memory instead of
/// graphics buffers, and pages are painted by the processor). The web
/// window also turns off hardware acceleration and WebGL in its settings.
pub const SAFE_ENV: [(&str, &str); 2] = [
    ("WEBKIT_DMABUF_RENDERER_FORCE_SHM", "1"),
    ("WEBKIT_SKIA_ENABLE_CPU_RENDERING", "1"),
];

/// Which page the web window shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Gallery,
    Terminal,
}

impl Kind {
    pub fn arg(self) -> &'static str {
        match self {
            Kind::Gallery => "gallery",
            Kind::Terminal => "terminal",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "gallery" => Some(Kind::Gallery),
            "terminal" => Some(Kind::Terminal),
            _ => None,
        }
    }

    /// May this window load `url`?
    pub fn allowed(self, url: &str) -> bool {
        match self {
            Kind::Gallery => gallery::allowed(url),
            Kind::Terminal => set::terminal_url_ok(url),
        }
    }
}

/// The web window's arguments (after the program name).
pub fn child_args(kind: Kind, safe: bool) -> Vec<&'static str> {
    let mut a = vec![ARG, kind.arg()];
    if safe {
        a.push(SAFE_ARG);
    }
    a
}

/// What the main screen writes on the web window's stdin: the address,
/// then the console session (an empty line when there is none).
pub fn handoff(url: &str, session: Option<&str>) -> Option<String> {
    let s = session.unwrap_or("");
    if url.contains(['\n', '\r']) || s.contains(['\n', '\r']) {
        return None;
    }
    Some(format!("{url}\n{s}\n"))
}

/// The web window reads its two lines back. The address must be one this
/// kind of window may load.
pub fn read_handoff(kind: Kind, url: &str, session: &str) -> Option<(String, Option<String>)> {
    let url = url.trim_end_matches(['\n', '\r']);
    let session = session.trim_end_matches(['\n', '\r']);
    if !kind.allowed(url) {
        return None;
    }
    let session = (!session.is_empty()).then(|| session.to_string());
    Some((url.to_string(), session))
}

/// What the main screen says to the gallery window on its stdin, after the
/// two lines of [`handoff`]. The window is started out of sight and stays
/// loaded while the console is signed in (owner, 2026-12-24: the gallery is
/// a part of ALP-OS, not a program that starts every time).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tell {
    /// Come to the front, in the dark or the light look.
    Show { dark: bool },
    /// Go out of sight; the page stays as it is.
    Hide,
}

impl Tell {
    pub fn line(self) -> &'static str {
        match self {
            Tell::Show { dark: true } => "show dark\n",
            Tell::Show { dark: false } => "show light\n",
            Tell::Hide => "hide\n",
        }
    }

    pub fn parse(line: &str) -> Option<Tell> {
        match line.trim() {
            "show dark" => Some(Tell::Show { dark: true }),
            "show light" => Some(Tell::Show { dark: false }),
            "hide" => Some(Tell::Hide),
            _ => None,
        }
    }
}

/// What a web window says every [`BEAT_SECS`] from its main loop: it lives.
pub const ALIVE: &str = "alive";
pub const BEAT_SECS: u32 = 2;
/// Seconds without a word before a window counts as frozen: a frozen one
/// covers the whole screen and takes every key, so nobody gets past it
/// (owner report 0.3.5). The first word may take longer: it starts.
pub const SILENT_SECS: u32 = 15;
pub const START_SECS: u32 = 45;

/// Is a window frozen that said nothing for `silent` looks (one a second)?
/// Looks, not time: when the whole computer stood still, nobody looked.
pub fn frozen(silent: u32, spoke: bool) -> bool {
    silent >= if spoke { SILENT_SECS } else { START_SECS }
}

/// The person did something: more than the window saying that it lives.
pub fn used(said: &str) -> bool {
    said.lines().any(|l| !matches!(l.trim(), "" | ALIVE))
}

/// How soon the kernel ends a web window when the memory is used up: before
/// the screen and alpd, after smart search and face recognition. Raising the
/// own number is always allowed.
pub const OOM_FILE: &str = "/proc/self/oom_score_adj";
pub const OOM_SCORE: &str = "500";

/// The most memory one web page may take, in MiB, from the text of
/// /proc/meminfo: well below the ceiling of the whole screen
/// (`alp-screen-limits`, the same sums). WebKit then ends the page and the
/// window says so, instead of the screen standing still at its ceiling.
pub fn page_limit_mib(meminfo: &str) -> u32 {
    let total = meminfo
        .lines()
        .find_map(|l| l.strip_prefix("MemTotal:"))
        .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
        .unwrap_or(0)
        / 1024;
    let screen = (total * 35 / 100).clamp(1536, 4096);
    u32::try_from(screen * 65 / 100).unwrap_or(1000)
}

/// Free memory the gallery needs to be loaded before anyone opens it. With
/// less it loads when it is opened, as before.
const EARLY_KIB: u64 = 1_500_000;

/// `meminfo`: the text of /proc/meminfo.
pub fn room_to_load_early(meminfo: &str) -> bool {
    meminfo
        .lines()
        .find_map(|l| l.strip_prefix("MemAvailable:"))
        .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
        .is_some_and(|k| k >= EARLY_KIB)
}

/// Where the person goes from a web window, or how the window ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The person pressed Home (or Back).
    Home,
    /// The person pressed Secret folder in the gallery window. The folder
    /// itself opens on the main screen, never in a web page.
    Secret,
    /// The person pressed one of the top bar's buttons in the gallery
    /// window (owner, 2026-12-23: the bar stays inside the gallery); the
    /// main screen does what its own button does.
    Bar(BarPress),
    /// The person pressed Upload in the gallery window (demo 0.36): Files'
    /// import page opens on the main screen (the photo service's own
    /// upload froze the screen).
    Upload,
    /// The person pressed the way to Settings on the gallery's search page
    /// (demo 0.45): Settings > Gallery, with smart search.
    Search,
    /// Anything else: a crash, a kill, an error.
    Stopped,
}

/// The top bar buttons the gallery window passes on to the main screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarPress {
    Settings,
    Power,
    Bell,
    Network,
    Battery,
    Clock,
}

impl BarPress {
    pub const ALL: [BarPress; 6] = [
        BarPress::Settings,
        BarPress::Power,
        BarPress::Bell,
        BarPress::Network,
        BarPress::Battery,
        BarPress::Clock,
    ];

    /// The line the gallery window says for it.
    pub fn word(self) -> &'static str {
        match self {
            BarPress::Settings => "bar:settings",
            BarPress::Power => "bar:power",
            BarPress::Bell => "bar:bell",
            BarPress::Network => "bar:network",
            BarPress::Battery => "bar:battery",
            BarPress::Clock => "bar:clock",
        }
    }
}

/// The light/dark switch pressed in the gallery window: "look:dark" or
/// "look:light" (the last one said wins); the window stays open.
pub fn look_said(said: &str) -> Option<bool> {
    said.lines().rev().find_map(|l| match l.trim() {
        "look:dark" => Some(true),
        "look:light" => Some(false),
        _ => None,
    })
}

/// What the web window says when the person leaves it ([`Ended::Home`], or
/// where else the person goes); `None`: only that it was used.
pub fn goes_to(said: &str) -> Option<Ended> {
    if let Some(b) = BarPress::ALL
        .into_iter()
        .find(|b| said.lines().any(|l| l.trim() == b.word()))
    {
        Some(Ended::Bar(b))
    } else if said.contains("secret") {
        Some(Ended::Secret)
    } else if said.lines().any(|l| l.trim() == "upload") {
        Some(Ended::Upload)
    } else if said.lines().any(|l| l.trim() == "search") {
        Some(Ended::Search)
    } else {
        said.contains("home").then_some(Ended::Home)
    }
}

/// `exited`: the process ended by itself (not by a signal); `status`: its
/// exit status then.
pub fn ended(exited: bool, status: i32) -> Ended {
    if exited && status == 0 {
        Ended::Home
    } else {
        Ended::Stopped
    }
}

/// Test hook (VM tests only): the environment variable that turns it on.
/// Never set by the image; a test adds it with a unit drop-in.
pub const TEST_HOOK_ENV: &str = "ALP_SCREEN_TEST_PRESS";

/// One press asked by a VM test through the file named in
/// [`TEST_HOOK_ENV`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestPress {
    /// Sign in on the lock screen with this password.
    SignIn(String),
    /// The Photos button on Home.
    Photos,
    /// The Home button.
    Home,
    /// Settings > Advanced > Terminal, with this password.
    Terminal(String),
    /// No press: only write what the screen shows now (the status file).
    Status,
    /// The setup page's forward button (Continue), when it can be pressed.
    Next,
    /// The setup page's Back button.
    Back,
    /// Opens an empty pop-up, to see that the lock closes it.
    Dialog,
}

/// The status file next to the press file: what the screen showed after
/// the last press (VM test diagnostics).
pub fn test_status_path(press: &std::path::Path) -> std::path::PathBuf {
    let mut p = press.as_os_str().to_owned();
    p.push(".status");
    p.into()
}

pub fn parse_test_press(line: &str) -> Option<TestPress> {
    // Only the line's end: a password may begin or end with a space.
    let line = line.trim_end_matches(['\r', '\n']);
    let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
    match (word, rest.is_empty()) {
        ("photos", true) => Some(TestPress::Photos),
        ("home", true) => Some(TestPress::Home),
        ("status", true) => Some(TestPress::Status),
        ("next", true) => Some(TestPress::Next),
        ("back", true) => Some(TestPress::Back),
        ("dialog", true) => Some(TestPress::Dialog),
        ("signin", false) => Some(TestPress::SignIn(rest.to_string())),
        ("terminal", false) => Some(TestPress::Terminal(rest.to_string())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_session_goes_on_stdin_never_in_the_arguments() {
        let a = child_args(Kind::Gallery, false);
        assert_eq!(a, vec!["--web", "gallery"]);
        assert_eq!(
            child_args(Kind::Terminal, true),
            vec!["--web", "terminal", "--safe"]
        );
        let h = handoff("http://127.0.0.1:8412/", Some("tok")).unwrap();
        assert_eq!(h, "http://127.0.0.1:8412/\ntok\n");
        assert_eq!(
            handoff("http://127.0.0.1:8412/", None).unwrap(),
            "http://127.0.0.1:8412/\n\n"
        );
        assert!(handoff("http://127.0.0.1:8412/\nx", None).is_none());
        assert!(handoff("http://127.0.0.1:8412/", Some("a\nb")).is_none());
    }

    #[test]
    fn the_web_window_loads_only_its_own_address() {
        assert_eq!(
            read_handoff(Kind::Gallery, "http://127.0.0.1:8412/\n", "tok\n"),
            Some(("http://127.0.0.1:8412/".into(), Some("tok".into())))
        );
        assert_eq!(
            read_handoff(Kind::Gallery, "http://127.0.0.1:8412/", ""),
            Some(("http://127.0.0.1:8412/".into(), None))
        );
        assert!(read_handoff(Kind::Gallery, "http://127.0.0.1:8413/x", "").is_none());
        assert!(read_handoff(Kind::Gallery, "https://example.com/", "").is_none());
        assert!(read_handoff(Kind::Terminal, "http://127.0.0.1:8413/abc", "").is_some());
        assert!(read_handoff(Kind::Terminal, "http://127.0.0.1:8412/", "").is_none());
        assert_eq!(Kind::parse("gallery"), Some(Kind::Gallery));
        assert_eq!(Kind::parse("terminal"), Some(Kind::Terminal));
        assert_eq!(Kind::parse("other"), None);
    }

    #[test]
    fn the_main_screen_shows_and_hides_the_gallery() {
        for t in [
            Tell::Show { dark: true },
            Tell::Show { dark: false },
            Tell::Hide,
        ] {
            assert_eq!(Tell::parse(t.line()), Some(t));
        }
        assert_eq!(Tell::parse("show"), None);
    }

    #[test]
    fn a_small_computer_loads_the_gallery_only_when_it_is_opened() {
        assert!(room_to_load_early(
            "MemTotal: 8000000 kB\nMemAvailable:    3000000 kB\n"
        ));
        assert!(!room_to_load_early("MemAvailable: 900000 kB\n"));
        assert!(!room_to_load_early(""));
    }

    #[test]
    fn only_a_clean_exit_means_home() {
        assert_eq!(goes_to("touch\n"), None);
        assert_eq!(goes_to("touch\nhome\n"), Some(Ended::Home));
        assert_eq!(goes_to("touch\nsecret\n"), Some(Ended::Secret));
        assert_eq!(goes_to("touch\nupload\n"), Some(Ended::Upload));
        assert_eq!(goes_to("touch\nsearch\n"), Some(Ended::Search));
        assert_eq!(
            goes_to("touch\nbar:settings\n"),
            Some(Ended::Bar(BarPress::Settings))
        );
        assert_eq!(goes_to("look:dark\n"), None);
        assert_eq!(look_said("touch\nlook:dark\nlook:light\n"), Some(false));
        assert_eq!(look_said("touch\n"), None);
        assert_eq!(ended(true, 0), Ended::Home);
        assert_eq!(ended(true, 1), Ended::Stopped);
        // Killed by a signal (SIGABRT from g_error, SIGSEGV, SIGKILL).
        assert_eq!(ended(false, 0), Ended::Stopped);
        assert_eq!(ended(false, 6), Ended::Stopped);
    }

    #[test]
    fn safe_mode_names_only_known_webkit_switches() {
        assert_eq!(
            SAFE_ENV,
            [
                ("WEBKIT_DMABUF_RENDERER_FORCE_SHM", "1"),
                ("WEBKIT_SKIA_ENABLE_CPU_RENDERING", "1"),
            ]
        );
    }

    #[test]
    fn a_window_that_says_nothing_is_frozen() {
        assert!(!frozen(SILENT_SECS - 1, true));
        assert!(frozen(SILENT_SECS, true));
        assert!(!frozen(SILENT_SECS, false), "it still starts");
        assert!(frozen(START_SECS, false));
        assert!(!used("alive\nalive\n"));
        assert!(used("alive\ntouch\n"));
        assert_eq!(goes_to("alive\n"), None);
    }

    #[test]
    fn a_page_stays_below_the_screens_ceiling() {
        let of = |gib: u64| page_limit_mib(&format!("MemTotal: {} kB\n", gib << 20));
        assert_eq!(of(4), 998);
        assert_eq!(of(8), 1863);
        assert_eq!(of(32), 2662);
        assert_eq!(page_limit_mib(""), 998);
    }

    #[test]
    fn test_presses_parse() {
        assert_eq!(parse_test_press("photos\n"), Some(TestPress::Photos));
        assert_eq!(parse_test_press("home"), Some(TestPress::Home));
        assert_eq!(parse_test_press("status"), Some(TestPress::Status));
        // T-SCREEN-01's walk of the setup pages (setup v3).
        assert_eq!(parse_test_press("next"), Some(TestPress::Next));
        assert_eq!(parse_test_press("back\n"), Some(TestPress::Back));
        assert_eq!(parse_test_press("dialog"), Some(TestPress::Dialog));
        assert_eq!(parse_test_press("next page"), None);
        assert_eq!(
            test_status_path(std::path::Path::new("/run/alp-kiosk/press")),
            std::path::PathBuf::from("/run/alp-kiosk/press.status")
        );
        assert_eq!(
            parse_test_press("signin pass word"),
            Some(TestPress::SignIn("pass word".into()))
        );
        assert_eq!(
            parse_test_press("terminal pw"),
            Some(TestPress::Terminal("pw".into()))
        );
        assert_eq!(parse_test_press("photos now"), None);
        assert_eq!(parse_test_press("signin"), None);
        assert_eq!(parse_test_press("rm -rf"), None);
    }
}
