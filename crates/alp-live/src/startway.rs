// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which way this computer started (ADR 0090), for the boot log: the usual
//! one or the older Macs' way, and whether the ALP-OS icon chose it. The
//! menu's own entry for older Macs looks the same afterwards, so without
//! this nobody could tell from a log.

use std::fs;
use std::path::Path;

/// Set by `alp-start.efi` (behind the ALP-OS icon) for one start.
const ALP_START: &str = "AlpStartWay-1c78a88b-9a22-4e69-b3b3-6e2203fed994";
/// Set by systemd-boot: the entry that it started.
const ENTRY: &str = "LoaderEntrySelected-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f";

/// A firmware variable without its four bytes of flags.
fn variable(root: &Path, name: &str) -> Option<Vec<u8>> {
    let raw = fs::read(root.join("sys/firmware/efi/efivars").join(name)).ok()?;
    raw.get(4..).map(<[u8]>::to_vec)
}

pub fn text(root: &Path) -> String {
    let cmdline = fs::read_to_string(root.join("proc/cmdline")).unwrap_or_default();
    let way = if cmdline.contains(alp_hw::inspect::DIRECT_START) {
        "older Macs"
    } else {
        "usual"
    };
    let chosen = match variable(root, ALP_START).as_deref() {
        Some(b"older-mac") => "the ALP-OS icon, which chose the older Macs' way by itself",
        Some(b"usual") => "the ALP-OS icon, which chose the usual way by itself",
        Some(w) if w.starts_with(b"without-menu") => {
            "by itself, because the menu did not start or ended with an error"
        }
        Some(_) => "the ALP-OS icon, with an answer that is not known here",
        None => {
            "not known: the ALP-OS icon left no word (another entry was picked, its program is from \
             before 0.3.7, or the firmware kept nothing)"
        }
    };
    let entry = variable(root, ENTRY).map_or_else(
        || "(not told)".to_owned(),
        |v| {
            let units: Vec<u16> = v
                .as_chunks()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .take_while(|u| *u != 0)
                .take(100)
                .collect();
            String::from_utf16_lossy(&units)
                .chars()
                .filter(|c| !c.is_control())
                .collect()
        },
    );
    format!("way: {way}\nstarted by: {chosen}\nentry: {entry}\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn computer(cmdline: &str, vars: &[(&str, Vec<u8>)]) -> String {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("alp-startway-{}-{n}", std::process::id()));
        let efi = d.join("sys/firmware/efi/efivars");
        fs::create_dir_all(&efi).unwrap();
        fs::create_dir_all(d.join("proc")).unwrap();
        fs::write(d.join("proc/cmdline"), cmdline).unwrap();
        for (name, value) in vars {
            let mut raw = vec![6, 0, 0, 0];
            raw.extend(value);
            fs::write(efi.join(name), raw).unwrap();
        }
        let t = text(&d);
        fs::remove_dir_all(&d).unwrap();
        t
    }

    fn wide(s: &str) -> Vec<u8> {
        s.encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    #[test]
    fn an_older_mac_behind_the_icon_and_by_hand() {
        let mac = r"quiet splash initrd=\EFI\alp-os-mac\initrd";
        let entry = (ENTRY, wide("alp-os-older-macs.conf"));
        let t = computer(mac, &[(ALP_START, b"older-mac".to_vec()), entry.clone()]);
        assert!(t.contains("way: older Macs\n"), "{t}");
        assert!(t.contains("chose the older Macs' way by itself"), "{t}");
        assert!(t.contains("entry: alp-os-older-macs.conf\n"), "{t}");
        let t = computer(mac, &[entry]);
        assert!(t.contains("way: older Macs\n"), "{t}");
        assert!(t.contains("not known"), "{t}");
    }

    #[test]
    fn the_usual_way_and_a_firmware_that_says_nothing() {
        let t = computer("quiet", &[(ALP_START, b"usual".to_vec())]);
        assert!(
            t.contains("way: usual\n") && t.contains("chose the usual way"),
            "{t}"
        );
        assert!(t.contains("entry: (not told)"), "{t}");
        let t = computer("quiet", &[(ALP_START, b"without-menu-usual".to_vec())]);
        assert!(t.contains("because the menu did not start"), "{t}");
        let t = text(Path::new("/nowhere"));
        assert!(t.contains("way: usual\n") && t.contains("not known"), "{t}");
    }

    /// The other two places that these names come from.
    #[test]
    fn the_names_are_the_ones_that_are_written() {
        let start = include_str!("../../alp-start/src/firmware.rs");
        let (name, owner) = ALP_START.split_once('-').unwrap();
        assert!(start.contains(&format!("cstr16!(\"{name}\")")));
        assert!(start.contains(owner));
        let words = include_str!("../../alp-start/src/lib.rs");
        for w in ["older-mac", "usual", "without-menu"] {
            assert!(words.contains(&format!("b\"{w}\"")), "{w}");
        }
    }
}
