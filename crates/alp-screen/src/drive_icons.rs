// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which picture a disk or an operating system has, on every screen (demo
//! 0.70 `dIco` and `diskIcon24`). One table: no screen chooses its own.
//!
//! A disk is drawn as what it is, never as what is on it: whether it is
//! empty, or holds files or an ALP-Archive, is in the words and the chip
//! beside it. Only a disk with another operating system is drawn as a
//! computer with that system's logo, where a screen asks for it
//! ([`with_system`]).

use serde_json::Value;

use crate::model::install::Disk;
use crate::pictures::Computer;
use crate::pictures::last::Source;
use crate::set::DiskItem;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// NVMe too: the word on the picture is the same.
    Ssd,
    /// A spinning disk.
    Hdd,
    /// A hard disk or an SSD in a USB case that does not say which: drawn
    /// as a disk with its cable, never called "HDD".
    Cased,
    Stick,
    Card,
}

/// A disk as its picture shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Drive {
    pub kind: Kind,
    /// Plugged in from outside: drawn with its cable.
    pub outside: bool,
}

/// In a sentence, like the other systems' names.
const OTHER: &str = "the operating system";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    Windows,
    MacOs,
    Linux,
    ChromeOs,
    /// One that nobody names (BSD, a lone start-up partition).
    Other,
}

impl System {
    /// By alpd's word, or by its name.
    pub fn parse(word: &str) -> Option<System> {
        match word {
            "windows" | "Windows" => Some(System::Windows),
            "macos" | "macOS" => Some(System::MacOs),
            "linux" | "Linux" => Some(System::Linux),
            "chrome_os" | "ChromeOS" => Some(System::ChromeOs),
            "other_os" | OTHER => Some(System::Other),
            _ => None,
        }
    }

    /// The system that alpd's disk rules name for this disk on any page
    /// (never an old ALP-OS: that has its own words).
    pub fn on_disk(d: &Disk) -> Option<System> {
        let of = |v: &Value| {
            let word = v.as_str()?;
            System::parse(word.strip_prefix("holds_").unwrap_or(word))
        };
        d.offers.as_object()?.values().find_map(|o| {
            of(&o["caution"]).or_else(|| of(&o["why"])).or_else(|| {
                let actions = o["actions"].as_array()?;
                actions.iter().find_map(|a| of(&a["loss"]))
            })
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            System::Windows => "Windows",
            System::MacOs => "macOS",
            System::Linux => "Linux",
            System::ChromeOs => "ChromeOS",
            System::Other => OTHER,
        }
    }

    /// The computer with its logo on the screen; a plain one where the demo
    /// has no logo.
    pub fn icon(self, on: Computer) -> &'static str {
        match (self, on) {
            (System::Windows, Computer::Laptop) => "alp:laptopwin",
            (System::Windows, Computer::Desktop) => "alp:displaywin",
            (System::MacOs, Computer::Laptop) => "alp:laptopmac",
            (System::MacOs, Computer::Desktop) => "alp:displaymac",
            (System::Linux, Computer::Laptop) => "alp:laptoplinux",
            (System::Linux, Computer::Desktop) => "alp:displaylinux",
            (System::ChromeOs | System::Other, Computer::Laptop) => "alp:laptop",
            (System::ChromeOs | System::Other, Computer::Desktop) => "alp:display",
        }
    }

    /// The same with a laptop's keyboard below it.
    pub fn icon_open(self, on: Computer) -> &'static str {
        match (self, on) {
            (System::Windows, Computer::Laptop) => "alp:laptoptopwin",
            (System::MacOs, Computer::Laptop) => "alp:laptoptopmac",
            (System::Linux, Computer::Laptop) => "alp:laptoptoplinux",
            (System::ChromeOs | System::Other, Computer::Laptop) => "alp:laptoptop",
            (_, Computer::Desktop) => self.icon(on),
        }
    }
}

impl Drive {
    pub const fn new(kind: Kind, outside: bool) -> Drive {
        Drive { kind, outside }
    }

    /// A disk of the setup's lists.
    pub fn of_disk(d: &Disk) -> Drive {
        let outside = !d.internal.unwrap_or(!d.usb);
        let start = d
            .offers
            .as_object()
            .is_some_and(|pages| pages.values().any(|o| o["why"] == "start_stick"));
        let kind = match d.kind.as_str() {
            _ if start => Kind::Stick,
            _ if d.usb_ssd => Kind::Ssd,
            "ssd" => Kind::Ssd,
            "card" => Kind::Card,
            "usb" if d.medium_out => Kind::Stick,
            "usb" if !d.usb_turns => Kind::Cased,
            _ => Kind::Hdd,
        };
        Drive::new(kind, outside)
    }

    /// A disk of Settings.
    pub fn of_item(d: &DiskItem) -> Drive {
        // The system's own disk inside the computer is reported as `stick`.
        let inside = d.kind == "internal"
            || (d.kind == "stick" && matches!(d.facts.link.as_str(), "nvme" | "sata"));
        let kind = match () {
            _ if !inside && (d.kind == "stick" || d.facts.stick) => Kind::Stick,
            _ if d.facts.ssd => Kind::Ssd,
            _ if !inside && !d.facts.turns => Kind::Cased,
            _ => Kind::Hdd,
        };
        Drive::new(kind, !inside)
    }

    pub fn icon(self) -> &'static str {
        match (self.kind, self.outside) {
            (Kind::Ssd, false) => "alp:ssd",
            (Kind::Ssd, true) => "alp:extssd",
            (Kind::Hdd | Kind::Cased, false) => "alp:hdd",
            (Kind::Hdd | Kind::Cased, true) => "alp:exthdd",
            (Kind::Stick, _) => "alp:usb",
            (Kind::Card, _) => "alp:sd",
        }
    }

    /// Its kind in a picture.
    pub fn word(self) -> &'static str {
        match self.kind {
            Kind::Ssd => "SSD",
            Kind::Hdd => "HDD",
            Kind::Stick | Kind::Cased => "USB",
            Kind::Card => "SD",
        }
    }

    /// What empties into the bin over LAST CHANCE!
    pub fn source(self) -> Source {
        Source::Disk(match self.kind {
            Kind::Ssd => Some("SSD"),
            Kind::Hdd | Kind::Cased => None,
            Kind::Stick => Some("USB"),
            Kind::Card => Some("SD"),
        })
    }
}

/// The computer with the system's logo for a disk that holds one: this
/// computer's shape for a disk inside it, a laptop for one plugged in.
pub fn with_system(d: Drive, os: Option<System>, on: Computer) -> &'static str {
    match os {
        Some(os) if d.outside => os.icon(Computer::Laptop),
        Some(os) => os.icon(on),
        None => d.icon(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Every row of the table, as the hand-back pictures show it.
    #[test]
    fn every_disk_and_system_has_its_picture() {
        let on = Computer::Laptop;
        for (what, kind, outside, os, icon) in [
            ("SSD inside", Kind::Ssd, false, None, "alp:ssd"),
            ("HDD inside", Kind::Hdd, false, None, "alp:hdd"),
            ("SSD on USB", Kind::Ssd, true, None, "alp:extssd"),
            ("HDD on USB", Kind::Hdd, true, None, "alp:exthdd"),
            ("USB stick", Kind::Stick, true, None, "alp:usb"),
            ("memory card", Kind::Card, true, None, "alp:sd"),
            (
                "Windows inside",
                Kind::Ssd,
                false,
                Some("windows"),
                "alp:laptopwin",
            ),
            (
                "macOS inside",
                Kind::Hdd,
                false,
                Some("macos"),
                "alp:laptopmac",
            ),
            (
                "Linux inside",
                Kind::Ssd,
                false,
                Some("linux"),
                "alp:laptoplinux",
            ),
            (
                "macOS on USB",
                Kind::Hdd,
                true,
                Some("macos"),
                "alp:laptopmac",
            ),
        ] {
            let os = os.and_then(System::parse);
            let got = with_system(Drive::new(kind, outside), os, on);
            assert_eq!(got, icon, "{what}");
            assert!(crate::icons::known(&icon[4..]).is_some(), "{what}");
        }
    }

    #[test]
    fn a_tower_has_a_screen_but_a_disk_from_outside_a_laptop() {
        let os = System::parse("Windows");
        let of = |outside| with_system(Drive::new(Kind::Ssd, outside), os, Computer::Desktop);
        assert_eq!(of(false), "alp:displaywin");
        assert_eq!(of(true), "alp:laptopwin");
    }

    #[test]
    fn the_setups_disks_are_what_they_say() {
        let of = |v: serde_json::Value| {
            let all = crate::model::install::disks(&json!({"disks": [v]}));
            Drive::of_disk(&all[0]).icon()
        };
        for (v, icon) in [
            (
                json!({"name": "a", "kind": "ssd", "internal": true}),
                "alp:ssd",
            ),
            (
                json!({"name": "a", "kind": "hdd", "internal": true}),
                "alp:hdd",
            ),
            (
                json!({"name": "a", "kind": "card", "internal": false}),
                "alp:sd",
            ),
            (
                json!({"name": "a", "kind": "usb", "internal": false, "medium_out": true}),
                "alp:usb",
            ),
            (
                json!({"name": "a", "kind": "usb", "internal": false, "usb_drive": true,
                    "usb_turns": true}),
                "alp:exthdd",
            ),
            // R06-6: it sleeps, or its case does not answer. No stick.
            (
                json!({"name": "a", "kind": "usb", "internal": false}),
                "alp:exthdd",
            ),
            // One that ALP-OS cannot read is drawn as what it is, too.
            (
                json!({"name": "a", "kind": "hdd", "internal": true, "usable": false,
                    "reason": {"key": "unreadable", "text": "x"}}),
                "alp:hdd",
            ),
            (
                json!({"name": "a", "kind": "usb", "internal": false, "usb_drive": true,
                    "ssd": true}),
                "alp:extssd",
            ),
            (
                json!({"name": "a", "kind": "ssd", "internal": true,
                    "offers": {"full_archive": {"show": "locked", "why": "start_stick"}}}),
                "alp:usb",
            ),
        ] {
            assert_eq!(of(v.clone()), icon, "{v}");
        }
    }

    /// R06-6: only a disk that said so is called a hard disk.
    #[test]
    fn a_disk_in_a_silent_case_is_never_called_a_hard_disk() {
        let of = |extra: &str| {
            let mut v = json!({"name": "a", "kind": "usb", "internal": false, "usb_drive": true});
            v[extra] = json!(true);
            let d = crate::model::install::disks(&json!({"disks": [v]})).remove(0);
            let words = (Drive::of_disk(&d).word(), crate::disk_cards::kind_shown(&d));
            assert_eq!(words.0, words.1, "{extra}");
            words.0
        };
        assert_eq!(of("usb_turns"), "HDD");
        assert_eq!(of("ssd"), "SSD");
        assert_eq!(of("usb_drive"), "USB");
    }
}
