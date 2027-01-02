// SPDX-License-Identifier: AGPL-3.0-or-later
//! The 0.3 icons (plan 0.3 task A1): the clickable demo's two icon sets as
//! SVG files under `assets/icons/`, made once by
//! `tools/extract-demo-icons.mjs` (nothing redrawn).
//!
//! - [`UI`]: 24 px line icons (`ui/<id>.svg`), drawn with `currentColor`.
//! - [`PACK`]: 128 px glyphs (`pack/light/<id>.svg`, `pack/dark/<id>.svg`):
//!   the main shape is `currentColor`, the few colours that carry meaning
//!   (blue, green, red, orange, yellow, purple) are fixed per mode.
//!
//! Screens name an icon by its demo id; [`file`] gives its path inside the
//! icon folder, so a missing id is caught by the tests, not on the screen.
//! The files are built into the screen ([`svg`], `icons_data.rs` made by
//! `tools/gen-icon-data.py`), so the image ships no icon folder; the
//! screen draws one in the theme's colour at its size with [`tinted`]
//! (GTK's own recolouring of "symbolic" icons fills shapes, which would
//! spoil these line drawings).

#[path = "icons_data.rs"]
mod data;

pub const UI: &[&str] = &[
    "apple",
    "bar",
    "bat",
    "bell",
    "cable",
    "card",
    "check",
    "chip",
    "clock",
    "cloud",
    "disk",
    "doc",
    "exp",
    "film",
    "folder",
    "gear",
    "globe",
    "home",
    "imp",
    "info",
    "key",
    "laptop",
    "list",
    "lockC",
    "lockO",
    "moon",
    "pc",
    "person",
    "phone",
    "pics",
    "power",
    "pwd",
    "rcode",
    "recov",
    "restart",
    "search",
    "sliders",
    "sparkle",
    "ssd",
    "stop",
    "sun",
    "tag",
    "trash",
    "trashw",
    "up",
    "usb",
    "usbs",
    "vol",
    "warn",
    "warntrash",
    "wifi",
    "win",
];

pub const PACK: &[&str] = &[
    "add",
    "aisearch",
    "alp",
    "archive",
    "bell",
    "binoculars",
    "calendar",
    "camera",
    "cancel",
    "checklist",
    "clock",
    "cpu",
    "display",
    "displaylinux",
    "displaymac",
    "displaywin",
    "done",
    "download",
    "drvar",
    "drvempty",
    "drvlinux",
    "drvlock",
    "drvmac",
    "drvoff",
    "drvos",
    "drvwin",
    "error",
    "exthdd",
    "exthddl",
    "extssd",
    "extssdl",
    "eye",
    "family",
    "file",
    "folder",
    "gallery",
    "gauge",
    "globe",
    "hazard",
    "hazardb",
    "hazardheat",
    "hdd",
    "hddar",
    "hddin",
    "health",
    "help",
    "home",
    "idle",
    "important",
    "importf",
    "info",
    "install",
    "key",
    "keyboard",
    "lan",
    "laptop",
    "laptoplinux",
    "laptopmac",
    "laptoptop",
    "laptoptoplinux",
    "laptoptopmac",
    "laptoptopwin",
    "laptopwin",
    "live",
    "location",
    "lock",
    "m2",
    "person",
    "personadd",
    "phone",
    "phonebackup",
    "photo",
    "plug",
    "power",
    "pwfield",
    "qr",
    "ram",
    "refresh",
    "restart",
    "restore",
    "router",
    "sd",
    "search",
    "secret",
    "server",
    "settings",
    "shield",
    "ssd",
    "ssdar",
    "ssdin",
    "stop",
    "stophand",
    "textsize",
    "theme",
    "tower",
    "trash",
    "unlock",
    "unplug",
    "update",
    "usb",
    "usbalp",
    "usbr",
    "video",
    "wifi",
    "words",
];

/// The icon's path inside the icon folder: a glyph from [`PACK`] in the
/// light or dark colours, else a line icon from [`UI`]. `None` for an id
/// that is in neither list.
pub fn file(id: &str, dark: bool) -> Option<String> {
    if PACK.contains(&id) {
        Some(format!(
            "pack/{}/{id}.svg",
            if dark { "dark" } else { "light" }
        ))
    } else if UI.contains(&id) {
        Some(format!("ui/{id}.svg"))
    } else {
        None
    }
}

/// The demo's `symbols`: line icons it draws with a glyph of the pack.
const SYMBOLS: &[(&str, &str)] = &[
    ("lockC", "lock"),
    ("lockO", "unlock"),
    ("check", "done"),
    ("warn", "hazard"),
    ("gear", "settings"),
    ("moon", "idle"),
    ("cable", "lan"),
    ("disk", "hdd"),
    ("usbs", "usb"),
    ("chip", "cpu"),
    ("bar", "gauge"),
    ("pics", "gallery"),
    ("film", "video"),
    ("doc", "file"),
    ("imp", "importf"),
    ("exp", "download"),
    ("rcode", "words"),
    ("pwd", "key"),
    ("list", "checklist"),
    ("trashw", "trash"),
    ("warntrash", "trash"),
    ("recov", "restore"),
    ("pc", "laptop"),
];

/// The bar's battery with its level inside (owner, 0.3.65: the empty
/// outline read as an empty battery): green with a bolt while it charges,
/// red when it is nearly empty. `bar`: what the bolt is cut out of.
pub fn battery(percent: u8, charging: bool, bar: &str) -> String {
    let level = percent.min(100);
    let wide = (22.0 * f32::from(level) / 100.0).max(1.5);
    let ink = match (charging, level) {
        (true, _) => "#33b864",
        (false, 0..=20) => "#ff7b63",
        _ => "currentColor",
    };
    let bolt = match charging {
        true => format!(
            r##"<path d="M16 2.8 9.8 10h4l-1.2 5.2L19 8h-4.2z" fill="{bar}" stroke="{bar}" stroke-width="1.4" stroke-linejoin="round"/><path d="M16 2.8 9.8 10h4l-1.2 5.2L19 8h-4.2z" fill="#fff"/>"##
        ),
        false => String::new(),
    };
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 -7 32 32"><rect x="1" y="1.5" width="27" height="15" rx="4.5" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M30 6.5v5" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"/><rect x="3.5" y="4" width="{wide}" height="10" rx="2.2" fill="{ink}"/>{bolt}</svg>"#
    )
}

/// The id of the drawing the demo shows for `id` (its own `symbols` table
/// first), or `None` for an id it does not have.
pub fn known(id: &str) -> Option<&'static str> {
    let id = SYMBOLS
        .iter()
        .find(|(from, _)| *from == id)
        .map_or(id, |(_, to)| to);
    PACK.iter().chain(UI).find(|x| **x == id).copied()
}

/// The demo's drawing for a theme icon the screen names, so a page that
/// still uses a theme name shows the demo's icon.
pub fn for_theme_icon(name: &str) -> Option<&'static str> {
    known(match name.strip_suffix("-symbolic").unwrap_or(name) {
        "phone" => "phone",
        "network-wireless" => "wifi",
        "network-wired" => "cable",
        "drive-harddisk" | "drive-multidisk" => "disk",
        "drive-removable-media" | "media-removable" => "usb",
        "preferences-system-time" | "document-open-recent" => "clock",
        "preferences-desktop-locale" => "globe",
        "image-x-generic" => "pics",
        "folder" => "folder",
        "computer" => "pc",
        "channel-secure" | "changes-prevent" | "system-lock-screen" => "lockC",
        "channel-insecure" | "changes-allow" => "lockO",
        "dialog-warning" | "dialog-error" => "warn",
        "dialog-information" | "help-about" => "info",
        "user-trash" | "edit-delete" => "trash",
        "object-select" => "check",
        "view-refresh" | "system-reboot" => "restart",
        "software-update-available" => "update",
        "system-shutdown" => "power",
        "document-edit" => "rcode",
        "send-to" | "folder-download" => "exp",
        "preferences-system" | "alp-settings" => "gear",
        "dialog-password" => "pwd",
        "audio-volume-high" => "vol",
        "system-search" => "search",
        "preferences-system-notifications" => "bell",
        "weather-clear" => "sun",
        "zoom-in" => "textsize",
        "text-x-generic" => "doc",
        "video-x-generic" => "film",
        "video-display" => "display",
        "go-home" => "home",
        "alp-stop" => "stophand",
        _ => return None,
    })
}

/// The icon's SVG text, built into the screen.
pub fn svg(id: &str, dark: bool) -> Option<&'static str> {
    let f = file(id, dark)?;
    data::DATA.iter().find(|(p, _)| *p == f).map(|(_, s)| *s)
}

/// The drawing in one colour, as the demo shows an icon beside words (its
/// `uiGlyph`): the pack's blue and green parts take the icon's own colour;
/// red, yellow and orange keep their meaning. The gallery keeps its picture
/// in blues.
pub fn one_colour(id: &str, svg: &str) -> String {
    let swap = |s: String, from: &[&str], to: &str| from.iter().fold(s, |s, f| s.replace(f, to));
    match id {
        "gallery" => {
            let sky = swap(svg.to_string(), &["#6aa9f5", "#8cc2f5"], "currentColor");
            let hills = swap(sky, &GREEN, "#2a6dcc");
            swap(hills, &["#ffd60a", "#f6c026"], "#ffffff")
        }
        _ => swap(
            swap(svg.to_string(), &BLUE, "currentColor"),
            &GREEN,
            "currentColor",
        ),
    }
}

const BLUE: [&str; 2] = ["#3b8eff", "#0071e3"];
const GREEN: [&str; 2] = ["#34c759", "#1e8e3e"];

/// The drawing in two colours only: `ink`, and `paper` where it has parts
/// in colours of its own (the small mark on a folder).
pub fn two_colours(svg: &str, ink: &str, paper: &str) -> String {
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(i) = rest.find("\"#") {
        let (before, at) = rest.split_at(i + 1);
        out.push_str(before);
        let hex = at
            .get(..7)
            .filter(|h| at[7..].starts_with('"') && h[1..].chars().all(|c| c.is_ascii_hexdigit()));
        match hex {
            Some(h) => {
                out.push_str(paper);
                rest = &at[h.len()..];
            }
            // Three digits: the black and white of a mask.
            None => {
                out.push('#');
                rest = &at[1..];
            }
        }
    }
    out.push_str(rest);
    out.replace("currentColor", ink)
}

/// `svg` drawn in `color` (a CSS colour such as `#242424`) at `px` x `px`:
/// `currentColor` becomes the colour and the outer size the one asked
/// (the view box keeps the drawing's proportions).
pub fn tinted(svg: &str, color: &str, px: u32) -> String {
    let color: String = color
        .chars()
        .filter(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '#' | '(' | ')' | ',' | '.' | ' ' | '%' | '/' | '-')
        })
        .collect();
    let mut s = svg.replace("currentColor", &color);
    if let Some(end) = s.find('>') {
        let head = &s[..end];
        let size = |head: &str, attr: &str| -> String {
            let key = format!(" {attr}=\"");
            match head.find(&key) {
                Some(i) => {
                    let from = i + key.len();
                    let to = head[from..].find('"').map_or(head.len(), |j| from + j);
                    format!("{}{px}{}", &head[..from], &head[to..])
                }
                None => format!("{head}{key}{px}\""),
            }
        };
        let head = size(&size(head, "width"), "height");
        s = format!("{head}{}", &s[end..]);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::PathBuf;

    #[test]
    fn the_battery_shows_its_level() {
        let b = |p, c| battery(p, c, "#f6f5ec");
        assert!(b(50, false).contains(r#"width="11""#));
        assert!(b(0, false).contains(r#"width="1.5""#));
        assert!(b(200, false).contains(r#"width="22""#));
        assert!(!b(50, false).contains("#ff7b63") && b(20, false).contains("#ff7b63"));
        assert!(b(20, true).contains("#33b864") && !b(20, true).contains("#ff7b63"));
    }

    #[test]
    fn a_theme_name_gives_the_demos_drawing() {
        assert_eq!(for_theme_icon("object-select-symbolic"), Some("done"));
        assert_eq!(for_theme_icon("changes-allow-symbolic"), Some("unlock"));
        assert_eq!(for_theme_icon("alp-stop"), Some("stophand"));
        assert_eq!(for_theme_icon("go-next-symbolic"), None);
        assert_eq!(known("wifi"), Some("wifi"));
        assert_eq!(known("no such icon"), None);
        for (from, to) in SYMBOLS {
            assert!(PACK.contains(to), "{from} -> {to}");
        }
    }

    #[test]
    fn an_icon_beside_words_has_one_colour() {
        for dark in [false, true] {
            let t = one_colour("wifi", svg("wifi", dark).unwrap());
            assert!(t.contains("currentColor"));
            assert!(!t.contains("#3b8eff") && !t.contains("#0071e3"));
            // The mountain on a computer too.
            for id in ["laptop", "display"] {
                let drawn = svg(id, dark).unwrap();
                assert!(BLUE.iter().any(|b| drawn.contains(b)), "{id}");
                let t = one_colour(id, drawn);
                assert!(!BLUE.iter().any(|b| t.contains(b)), "{id}");
            }
            // A warning's red or yellow stays.
            let g = one_colour("gallery", svg("gallery", dark).unwrap());
            assert!(g.contains("#2a6dcc"));
        }
    }

    #[test]
    fn every_icon_is_built_in_and_drawn_in_the_colour_and_size_asked() {
        assert_eq!(data::DATA.len(), UI.len() + 2 * PACK.len());
        for id in UI.iter().chain(PACK) {
            for dark in [false, true] {
                let f = file(id, dark).unwrap();
                let on_disk = std::fs::read_to_string(dir().join(&f)).unwrap();
                assert_eq!(svg(id, dark), Some(on_disk.as_str()), "{f}");
            }
        }
        assert_eq!(svg("nope", false), None);
        let t = tinted(svg("lockC", false).unwrap(), "#242424", 48);
        assert!(!t.contains("currentColor"));
        assert!(t.contains("stroke=\"#242424\""), "{t}");
        assert!(t.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"48\" height=\"48\" viewBox=\"0 0 24 24\""));
        // A colour cannot break out of its attribute.
        let t = tinted(
            "<svg width=\"1\" height=\"1\"><path stroke=\"currentColor\"/></svg>",
            "red\"/><x",
            8,
        );
        assert!(!t.contains("<x") && !t.contains("red\"/"));
        // No size on the drawing: one is added.
        let t = tinted("<svg viewBox=\"0 0 2 2\"></svg>", "#fff", 16);
        assert_eq!(
            t,
            "<svg viewBox=\"0 0 2 2\" width=\"16\" height=\"16\"></svg>"
        );
    }

    fn dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/icons")
    }

    #[test]
    fn every_listed_icon_has_its_files_and_nothing_else_is_there() {
        for id in UI.iter().chain(PACK) {
            for dark in [false, true] {
                let f = file(id, dark).unwrap();
                assert!(dir().join(&f).is_file(), "missing {f}");
            }
        }
        for (sub, list) in [("ui", UI), ("pack/light", PACK), ("pack/dark", PACK)] {
            let mut on_disk: Vec<String> = std::fs::read_dir(dir().join(sub))
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            on_disk.sort();
            let mut want: Vec<String> = list.iter().map(|i| format!("{i}.svg")).collect();
            want.sort();
            assert_eq!(on_disk, want, "{sub}");
        }
    }

    #[test]
    fn files_are_plain_self_contained_svg() {
        for id in UI.iter().chain(PACK) {
            for dark in [false, true] {
                let f = file(id, dark).unwrap();
                let s = std::fs::read_to_string(dir().join(&f)).unwrap();
                assert!(
                    s.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""),
                    "{f}"
                );
                assert!(s.contains("viewBox=\"0 0 "), "{f}");
                // No script, no outside file or address, no CSS variable
                // left for a renderer that has none.
                for bad in [
                    "<script",
                    "href=\"http",
                    "xlink:href=\"http",
                    "var(--",
                    "@import",
                    "<foreignObject",
                ] {
                    assert!(!s.contains(bad), "{f} has {bad}");
                }
            }
        }
    }

    #[test]
    fn ids_used_by_the_0_3_pages_resolve() {
        for id in [
            "lockC", "lockO", "check", "warn", "info", "gear", "bell", "wifi", "phone", "folder",
            "disk",
        ] {
            assert!(file(id, false).is_some(), "{id}");
        }
        assert_eq!(
            file("laptop", true).as_deref(),
            Some("pack/dark/laptop.svg")
        );
        assert_eq!(file("lockC", true).as_deref(), Some("ui/lockC.svg"));
        assert_eq!(file("../x", false), None);
        assert_eq!(file("", false), None);
    }
}
