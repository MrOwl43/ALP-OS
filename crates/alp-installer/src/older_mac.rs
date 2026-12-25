// SPDX-License-Identifier: AGPL-3.0-or-later
//! The start entry "ALP-OS (older Macs)" on the installed disk (ADR 0030).
//!
//! The firmware of some older Macs damages the initrd that a UKI hands over;
//! such a computer starts only through the kernel's own `initrd=` path. The
//! image build makes that entry on the stick (image/older-macs/add-entry.py).
//! An install that leaves it out succeeds and then never starts.

use alp_hw::inspect::{DIRECT_START as INITRD, direct_start};

/// Folder of the kernel and initrd, and the entry, on the ESP.
pub const DIR: &str = "EFI/alp-os-mac";
pub const FILES: [&str; 2] = ["linux.efi", "initrd"];
pub const ENTRY: &str = "loader/entries/alp-os-older-macs.conf";

/// Whether the installed disk gets the entry, and as what.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// Not this computer.
    No,
    /// In the menu, beside the usual start file.
    Offer,
    /// The entry that starts by itself: this computer has just shown that
    /// this way works, and the usual one may not.
    Default,
}

/// `cmdline` of the running system, `vendor` from the firmware (DMI).
pub fn need(cmdline: &str, vendor: &str) -> Need {
    let apple = vendor.trim().to_ascii_lowercase().starts_with("apple");
    let direct = direct_start(cmdline);
    // "Safe graphics" and "start errors" also start the kernel directly. On
    // another maker's computer that says something about its graphics only.
    let to_find_faults = cmdline
        .split_whitespace()
        .any(|w| w == "nomodeset" || w == "plymouth.enable=0");
    match (direct, apple) {
        (true, true) => Need::Default,
        (true, false) if !to_find_faults => Need::Default,
        (true, false) | (false, true) => Need::Offer,
        (false, false) => Need::No,
    }
}

/// The stick's entry fits the system that is copied: the same verity root.
pub fn fits(entry: &str, roothash: Option<&str>) -> bool {
    let Some(h) = roothash else { return false };
    options(entry).is_some_and(|o| o.split_whitespace().any(|w| w == format!("roothash={h}")))
}

fn options(entry: &str) -> Option<&str> {
    entry.lines().find_map(|l| l.strip_prefix("options "))
}

/// The entry for the new disk: the stick's, naming the new ESP. A Mac that
/// was started with "safe graphics" keeps `nomodeset`.
pub fn entry_for(entry: &str, esp_partuuid: &str, cmdline: &str) -> String {
    let safe = cmdline.split_whitespace().any(|w| w == "nomodeset");
    let mut out = String::new();
    for line in entry.lines() {
        if let Some(o) = line.strip_prefix("options ") {
            let mut options: Vec<String> = o
                .split_whitespace()
                .filter(|w| !w.starts_with("alp.esp=") && *w != INITRD)
                .map(str::to_string)
                .collect();
            if safe {
                options.extend(["nomodeset".into(), "plymouth.enable=0".into()]);
            }
            options.push(format!("alp.esp={esp_partuuid}"));
            options.push(INITRD.into());
            out.push_str(&format!("options {}\n", options.join(" ")));
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// `loader.conf` with this entry as the one that starts by itself.
pub fn as_default(loader_conf: &str) -> String {
    let mut out: String = loader_conf
        .lines()
        .filter(|l| l.split_whitespace().next() != Some("default"))
        .flat_map(|l| [l, "\n"])
        .collect();
    let id = ENTRY.rsplit('/').next().unwrap_or(ENTRY);
    out.push_str(&format!("default {id}\n"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const STICK: &str = "# made by the build\ntitle ALP-OS (older Macs)\nefi /EFI/alp-os-mac/linux.efi\noptions quiet roothash=abc splash alp.esp=0000 initrd=\\EFI\\alp-os-mac\\initrd\n";

    #[test]
    fn only_a_computer_that_needs_the_entry_gets_it() {
        let direct = |w: &str| format!("quiet {w} alp.esp=x {INITRD}\n");
        assert_eq!(need("quiet splash", "LENOVO"), Need::No);
        assert_eq!(need("quiet splash", "Apple Inc.\n"), Need::Offer);
        assert_eq!(need(&direct("splash"), "Apple Inc."), Need::Default);
        assert_eq!(need(&direct("nomodeset"), "Apple Inc."), Need::Default);
        assert_eq!(need(&direct("splash"), "Hackbook"), Need::Default);
        assert_eq!(need(&direct("nomodeset"), "LENOVO"), Need::Offer);
        assert_eq!(need(&direct("plymouth.enable=0"), "LENOVO"), Need::Offer);
    }

    #[test]
    fn the_entry_names_the_new_disk_and_the_same_system() {
        assert!(fits(STICK, Some("abc")));
        assert!(!fits(STICK, Some("ab")), "another version");
        assert!(!fits(STICK, None));
        let e = entry_for(STICK, "1111", "quiet");
        assert!(e.contains(
            "\noptions quiet roothash=abc splash alp.esp=1111 initrd=\\EFI\\alp-os-mac\\initrd\n"
        ));
        assert!(e.contains("\nefi /EFI/alp-os-mac/linux.efi\n") && !e.contains("0000"));
        assert!(
            entry_for(STICK, "1111", "x nomodeset y")
                .contains("splash nomodeset plymouth.enable=0 alp.esp=1111 initrd=")
        );
    }

    #[test]
    fn the_default_is_named_once() {
        assert_eq!(
            as_default("editor no\ndefault x\ntimeout 3"),
            "editor no\ntimeout 3\ndefault alp-os-older-macs.conf\n"
        );
    }
}
