// SPDX-License-Identifier: AGPL-3.0-or-later
//! `EFI/BOOT/alp-start.efi`: what the menu's ALP-OS icon starts. For an older
//! Mac (lib.rs) it names that entry to systemd-boot for this one start, then
//! hands over to it, as for every other computer.
#![cfg_attr(target_os = "uefi", no_main, no_std)]

#[cfg(target_os = "uefi")]
mod start {
    use alp_start::{DIRECT_ENTRY, OLDER_MAC, USUAL, firmware, older_mac};
    use uefi::boot;
    use uefi::data_types::{CStr16, CString16};
    use uefi::prelude::*;
    use uefi::runtime::{self, VariableAttributes, VariableVendor};
    use uefi::system;

    /// systemd's own variables (its Boot Loader Interface).
    const LOADER: VariableVendor =
        VariableVendor(uefi::guid!("4a67b082-0a4c-41cf-b6c7-440b29bb8c4f"));
    const ONE_SHOT: &CStr16 = cstr16!("LoaderEntryOneShot");
    /// ALP-OS's own (image/early-start keeps its tries under the same name).
    const ALP_OS: VariableVendor =
        VariableVendor(uefi::guid!("1c78a88b-9a22-4e69-b3b3-6e2203fed994"));
    const WAY: &CStr16 = cstr16!("AlpStartWay");

    #[entry]
    fn main() -> Status {
        name_the_entry();
        match firmware::load(firmware::SYSTEMD_BOOT).and_then(boot::start_image) {
            Ok(()) => Status::SUCCESS,
            // The menu shows it and stays.
            Err(e) => e.status(),
        }
    }

    fn name_the_entry() {
        let revision = system::uefi_revision();
        let vendor = alloc::string::String::from(system::firmware_vendor());
        // Gone at the next restart, whatever happens to this one.
        let this_start =
            VariableAttributes::BOOTSERVICE_ACCESS | VariableAttributes::RUNTIME_ACCESS;
        let mut way = USUAL;
        if older_mac(&vendor, (revision.major(), revision.minor()))
            && let Ok(entry) = CString16::try_from(DIRECT_ENTRY)
        {
            way = OLDER_MAC;
            let _ = runtime::set_variable(ONE_SHOT, &LOADER, this_start, entry.as_bytes());
        }
        // For the logs: this start came through the ALP-OS icon, and what was
        // chosen here (alp-live, startway.rs).
        let _ = runtime::set_variable(WAY, &ALP_OS, this_start, way);
    }
}

#[cfg(target_os = "uefi")]
extern crate alloc;

#[cfg(not(target_os = "uefi"))]
fn main() {
    eprintln!("alp-start runs in the computer's firmware (target x86_64-unknown-uefi)");
}
