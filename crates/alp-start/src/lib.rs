// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which way this computer starts (ADR 0090). Behind the menu's ALP-OS icon
//! there are two: systemd-boot with the usual start file, and the entry for
//! older Macs, where the kernel fetches its own initrd (ADR 0030). The
//! person is not asked: the firmware says what kind it is.
//!
//! Nothing is remembered from an earlier start. One that was switched off
//! half way looks like one that failed, and would put a healthy computer on
//! the way that cannot be updated.
#![no_std]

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

#[cfg(test)]
mod tests {
    use super::*;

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
