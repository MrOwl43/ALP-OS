// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which way this computer starts (ADR 0090). Behind the menu's one ALP-OS
//! icon there are two: systemd-boot with the usual start file, and the entry
//! for older Macs, where the kernel fetches its own initrd (ADR 0030). The
//! person is not asked: the firmware says what kind it is, and a way that did
//! not reach the system is followed by the other one.
//!
//! What is remembered is kept in the computer's own firmware, not on the
//! stick, which goes from one computer to another.
#![no_std]

/// The variable's name and owner. Two letters: the way, then how it went.
/// image/early-start/alp-early-start writes the second one from Linux.
pub const VARIABLE: &str = "AlpStart";
pub const OWNER: &str = "1c78a88b-9a22-4e69-b3b3-6e2203fed994";

/// The entry of the older Macs' way, as systemd-boot names it.
pub const DIRECT_ENTRY: &str = "alp-os-older-macs.conf";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// systemd-boot's own choice: the newest version, with its try counters.
    Normal,
    /// The older Macs' entry.
    Direct,
}

/// The way for this start, and what to remember now (`None`: nothing new, so
/// that a computer that starts well has nothing written at every start).
///
/// `vendor` and `revision` (2.70 is `(2, 70)`) are the firmware's own.
pub fn choose(vendor: &str, revision: (u16, u16), kept: Option<&[u8]>) -> (Way, Option<[u8; 2]>) {
    let way = match kept {
        Some(b"ng") => return (Way::Normal, None),
        Some(b"dg") => return (Way::Direct, None),
        // Tried, and the system never said that it was there.
        Some(b"nt") => Way::Direct,
        Some(b"dt") => Way::Normal,
        _ if older_mac(vendor, revision) => Way::Direct,
        _ => Way::Normal,
    };
    let tried = match way {
        Way::Normal => *b"nt",
        Way::Direct => *b"dt",
    };
    (way, Some(tried))
}

/// Apple's firmware from before UEFI 2 (it calls itself EFI 1.10): the kind
/// that damages the initrd of the usual start file. Newer Macs start as any
/// other computer does, and only that way can be updated (ADR 0087).
fn older_mac(vendor: &str, revision: (u16, u16)) -> bool {
    vendor.starts_with("Apple") && revision.0 < 2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_firmware_decides_the_first_time() {
        let first = |v, r| choose(v, r, None);
        assert_eq!(first("Apple", (1, 10)), (Way::Direct, Some(*b"dt")));
        assert_eq!(first("Apple", (2, 40)), (Way::Normal, Some(*b"nt")));
        for v in ["American Megatrends", "INSYDE Corp.", ""] {
            assert_eq!(first(v, (2, 70)), (Way::Normal, Some(*b"nt")));
            assert_eq!(first(v, (1, 10)), (Way::Normal, Some(*b"nt")));
        }
    }

    #[test]
    fn a_way_that_did_not_reach_the_system_is_followed_by_the_other() {
        for (vendor, revision) in [("Apple", (1, 10)), ("Lenovo", (2, 70))] {
            let (first, kept) = choose(vendor, revision, None);
            let (second, kept) = choose(vendor, revision, kept.as_ref().map(|k| &k[..]));
            assert_ne!(first, second);
            let (third, _) = choose(vendor, revision, kept.as_ref().map(|k| &k[..]));
            assert_eq!(first, third);
        }
    }

    #[test]
    fn a_way_that_worked_stays_and_nothing_is_written() {
        assert_eq!(choose("Apple", (1, 10), Some(b"ng")), (Way::Normal, None));
        assert_eq!(choose("Lenovo", (2, 70), Some(b"dg")), (Way::Direct, None));
    }

    #[test]
    fn anything_else_in_the_variable_counts_as_nothing() {
        for bad in [&b""[..], b"d", b"xg", b"dgg", b"\0\0"] {
            assert_eq!(choose("Apple", (1, 10), Some(bad)).0, Way::Direct);
            assert_eq!(choose("Lenovo", (2, 70), Some(bad)).0, Way::Normal);
        }
    }
}
