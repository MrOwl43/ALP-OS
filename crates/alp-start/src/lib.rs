// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which way this computer starts (ADR 0090). Behind the menu's ALP-OS icon
//! there are two: systemd-boot with the usual start file, and the entry for
//! older Macs, where the kernel fetches its own initrd (ADR 0030). The
//! person is not asked: the firmware says what kind it is.
//!
//! Nothing is remembered from an earlier start. One that was switched off
//! half way looks like one that failed, and would put a healthy computer on
//! the way that cannot be updated.
//!
//! And in which size and shape the menu before it is drawn (ADR 0108).
#![no_std]

extern crate alloc;

use alloc::format;
use alloc::string::String;

#[cfg(target_os = "uefi")]
pub mod firmware;

/// The entry of the older Macs' way, as systemd-boot names it.
pub const DIRECT_ENTRY: &str = "alp-os-older-macs.conf";

/// What `AlpStartWay` says for the logs: the way that was chosen here.
pub const OLDER_MAC: &[u8] = b"older-mac";
pub const USUAL: &[u8] = b"usual";

/// Whether this computer needs the older Macs' entry: Apple's firmware from
/// before UEFI 2 (it calls itself EFI 1.10), the kind that damages the
/// initrd of the usual start file. Newer Macs start as any other computer
/// does. `revision` (2.70 is `(2, 70)`) is the firmware's own.
pub fn older_mac(vendor: &str, revision: (u16, u16)) -> bool {
    vendor.starts_with("Apple") && revision.0 < 2
}

/// One size or shape of the menu: from this measure on, and the end of the
/// names of its files. image/refind/add-menu.py writes the files, and the
/// build stops when one is missing.
pub struct Step {
    pub from: usize,
    pub end: &'static str,
}

/// By the width of the screen: twice the size, one and a half, the usual.
pub const SIZES: [Step; 3] = [
    Step {
        from: 2560,
        end: "-2",
    },
    Step {
        from: 1921,
        end: "-1.5",
    },
    Step { from: 0, end: "" },
];

/// By 100 x width / height. rEFInd stretches the page with the title over the
/// whole screen; drawn for another shape, its letters would be out of shape.
pub const SHAPES: [Step; 5] = [
    Step {
        from: 205,
        end: "-21x9",
    },
    Step { from: 169, end: "" },
    Step {
        from: 155,
        end: "-16x10",
    },
    Step {
        from: 141,
        end: "-3x2",
    },
    Step {
        from: 0,
        end: "-4x3",
    },
];

fn step(steps: &'static [Step], measure: usize) -> Option<&'static str> {
    steps.iter().find(|s| measure >= s.from).map(|s| s.end)
}

/// The settings that rEFInd is started with on a screen of this width and
/// height. `None`: its own, `refind.conf`. So it is on the usual screen, when
/// the screen is not known, and when a file is not there (`there`: names
/// beside the menu).
pub fn settings(screen: Option<(usize, usize)>, there: impl Fn(&str) -> bool) -> Option<String> {
    let (width, height) = screen?;
    let size = step(&SIZES, width)?;
    let shape = step(&SHAPES, width.checked_mul(100)?.checked_div(height)?)?;
    let settings = format!("refind{size}{shape}.conf");
    let page = format!(r"icons{size}\background{shape}.png");
    (settings != "refind.conf" && there(&settings) && there(&page)).then_some(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_fits_the_screen() {
        for (width, height, want) in [
            (1366, 768, None),
            (1920, 1080, None),
            (1024, 768, Some("refind-4x3.conf")),
            (1280, 1024, Some("refind-4x3.conf")),
            (1280, 800, Some("refind-16x10.conf")),
            (1920, 1200, Some("refind-16x10.conf")),
            (2048, 1152, Some("refind-1.5.conf")),
            (2160, 1440, Some("refind-1.5-3x2.conf")),
            (2560, 1080, Some("refind-2-21x9.conf")),
            (2560, 1440, Some("refind-2.conf")),
            (2560, 1600, Some("refind-2-16x10.conf")),
            (2736, 1824, Some("refind-2-3x2.conf")),
            (3840, 2160, Some("refind-2.conf")),
            (5120, 1440, Some("refind-2-21x9.conf")),
        ] {
            let got = settings(Some((width, height)), |_| true);
            assert_eq!(got.as_deref(), want, "{width} x {height}");
        }
    }

    #[test]
    fn whatever_is_not_as_expected_it_is_the_usual_menu() {
        assert_eq!(settings(None, |_| true), None);
        assert_eq!(settings(Some((3840, 0)), |_| true), None);
        assert_eq!(settings(Some((usize::MAX, 1080)), |_| true), None);
        for gone in ["refind-2-16x10.conf", r"icons-2\background-16x10.png"] {
            assert_eq!(settings(Some((2560, 1600)), |f| f != gone), None);
        }
    }

    #[test]
    fn only_apples_old_firmware_is_an_older_mac() {
        assert!(older_mac("Apple", (1, 10)));
        assert!(!older_mac("Apple", (2, 40)));
        for v in ["American Megatrends", "INSYDE Corp.", "Lenovo", ""] {
            assert!(!older_mac(v, (2, 70)));
            assert!(!older_mac(v, (1, 10)));
        }
    }
}
