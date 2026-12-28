// SPDX-License-Identifier: AGPL-3.0-or-later
//! `EFI/BOOT/alp-start.efi`: what the menu's ALP-OS icon starts. For an older
//! Mac (lib.rs) it names that entry to systemd-boot for this one start, then
//! hands over to it, as for every other computer.
#![cfg_attr(target_os = "uefi", no_main, no_std)]

#[cfg(target_os = "uefi")]
mod start {
    use alp_start::{DIRECT_ENTRY, OLDER_MAC, USUAL, older_mac};
    use uefi::boot::{
        self, LoadImageSource, OpenProtocolAttributes, OpenProtocolParams, ScopedProtocol,
    };
    use uefi::data_types::{CStr16, CString16, Handle};
    use uefi::prelude::*;
    use uefi::proto::BootPolicy;
    use uefi::proto::ProtocolPointer;
    use uefi::proto::device_path::DevicePath;
    use uefi::proto::device_path::build::{DevicePathBuilder, media::FilePath};
    use uefi::proto::loaded_image::LoadedImage;
    use uefi::runtime::{self, VariableAttributes, VariableVendor};
    use uefi::system;

    const SYSTEMD_BOOT: &CStr16 = cstr16!(r"\EFI\systemd\systemd-bootx64.efi");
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
        match hand_over() {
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

    /// The protocol as it is, without taking it away from anyone: an exclusive
    /// open would first stop the driver that reads the disk.
    #[allow(unsafe_code)]
    fn look_at<P: ProtocolPointer + ?Sized>(handle: Handle) -> uefi::Result<ScopedProtocol<P>> {
        let params = OpenProtocolParams {
            handle,
            agent: boot::image_handle(),
            controller: None,
        };
        // SAFETY: both protocols are only read, and used up before the next
        // file starts. Nothing unloads this file or its disk until then: one
        // program runs at a time here.
        unsafe { boot::open_protocol(params, OpenProtocolAttributes::GetProtocol) }
    }

    /// Start systemd-boot from the disk that this file came from.
    fn hand_over() -> uefi::Result {
        let me = boot::image_handle();
        let disk = look_at::<LoadedImage>(me)?
            .device()
            .ok_or(Status::NO_MEDIA)?;
        let mut room = alloc::vec::Vec::new();
        let from = look_at::<DevicePath>(disk)?;
        let mut path = DevicePathBuilder::with_vec(&mut room);
        for node in from.node_iter() {
            path = path.push(&node).map_err(|_| Status::OUT_OF_RESOURCES)?;
        }
        let path = path
            .push(&FilePath {
                path_name: SYSTEMD_BOOT,
            })
            .and_then(DevicePathBuilder::finalize)
            .map_err(|_| Status::OUT_OF_RESOURCES)?;
        let next = boot::load_image(
            me,
            LoadImageSource::FromDevicePath {
                device_path: path,
                boot_policy: BootPolicy::ExactMatch,
            },
        )?;
        drop(from);
        boot::start_image(next)
    }
}

#[cfg(target_os = "uefi")]
extern crate alloc;

#[cfg(not(target_os = "uefi"))]
fn main() {
    eprintln!("alp-start runs in the computer's firmware (target x86_64-unknown-uefi)");
}
