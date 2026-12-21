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
//! Shipping the folder in the image (or a GResource bundle for GTK) is a
//! wiring step for the screen, not done here.

pub const UI: &[&str] = &[
    "apple",
    "bar",
    "bat",
    "bell",
    "cable",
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
    "sparkle",
    "ssd",
    "stop",
    "sun",
    "tag",
    "trash",
    "trashw",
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
    "hdd",
    "hddar",
    "hddin",
    "health",
    "help",
    "home",
    "idle",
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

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
