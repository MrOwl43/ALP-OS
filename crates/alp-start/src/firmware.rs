// SPDX-License-Identifier: AGPL-3.0-or-later
//! What both start files need from the firmware.

use alloc::vec::Vec;
use core::panic::PanicInfo;
use core::ptr;
use core::time::Duration;

use uefi::boot::{
    self, LoadImageSource, OpenProtocolAttributes, OpenProtocolParams, ScopedProtocol,
};
use uefi::data_types::{CStr16, Handle};
use uefi::prelude::*;
use uefi::proto::device_path::DevicePath;
use uefi::proto::device_path::build::{DevicePathBuilder, media::FilePath};
use uefi::proto::loaded_image::LoadedImage;
use uefi::proto::{BootPolicy, ProtocolPointer};
use uefi::runtime::{self, VariableAttributes, VariableVendor};

extern crate alloc;

/// What the ALP-OS icon of the menu starts.
pub const ALP_START: &CStr16 = cstr16!(r"\EFI\BOOT\alp-start.efi");
pub const SYSTEMD_BOOT: &CStr16 = cstr16!(r"\EFI\systemd\systemd-bootx64.efi");

/// ALP-OS's own variables (image/early-start keeps its tries under the same
/// name).
const ALP_OS: VariableVendor = VariableVendor(uefi::guid!("1c78a88b-9a22-4e69-b3b3-6e2203fed994"));
const WAY: &CStr16 = cstr16!("AlpStartWay");
/// Gone at the next restart, whatever happens to this one.
pub const THIS_START: VariableAttributes =
    VariableAttributes::BOOTSERVICE_ACCESS.union(VariableAttributes::RUNTIME_ACCESS);

/// What stands in `AlpStartWay` now.
pub fn way() -> Option<Vec<u8>> {
    let (way, _) = runtime::get_variable_boxed(WAY, &ALP_OS).ok()?;
    Some(way.into_vec())
}

/// For the logs: how this start came here (alp-live, startway.rs).
pub fn say_way(way: &[u8]) {
    let _ = runtime::set_variable(WAY, &ALP_OS, THIS_START, way);
}

/// A fault in these programs ends them with an error, and the firmware goes on
/// to its next start file. (The crate's own handler switches the computer off.)
#[panic_handler]
#[allow(unsafe_code)]
fn leave(_: &PanicInfo) -> ! {
    // SAFETY: nothing here is used afterwards, no event of ours waits, and
    // no text is handed over.
    let _ = unsafe { boot::exit(boot::image_handle(), Status::ABORTED, 0, ptr::null_mut()) };
    // The firmware did not take the program away.
    loop {
        boot::stall(Duration::from_secs(1));
    }
}

/// The protocol as it is, without taking it away from anyone: an exclusive
/// open would first stop the driver that reads the disk.
#[allow(unsafe_code)]
pub fn look_at<P: ProtocolPointer + ?Sized>(handle: Handle) -> uefi::Result<ScopedProtocol<P>> {
    let params = OpenProtocolParams {
        handle,
        agent: boot::image_handle(),
        controller: None,
    };
    // SAFETY: the protocols are used up before the next file starts. Nothing
    // unloads this file, its disk or the screen until then: one program runs
    // at a time here.
    unsafe { boot::open_protocol(params, OpenProtocolAttributes::GetProtocol) }
}

/// The disk that this file came from.
pub fn own_disk() -> uefi::Result<Handle> {
    let me = look_at::<LoadedImage>(boot::image_handle())?;
    me.device().ok_or_else(|| Status::NO_MEDIA.into())
}

/// A start file of that disk, ready to be started.
pub fn load(file: &CStr16) -> uefi::Result<Handle> {
    let mut room = Vec::new();
    let from = look_at::<DevicePath>(own_disk()?)?;
    let mut path = DevicePathBuilder::with_vec(&mut room);
    for node in from.node_iter() {
        path = path.push(&node).map_err(|_| Status::OUT_OF_RESOURCES)?;
    }
    let path = path
        .push(&FilePath { path_name: file })
        .and_then(DevicePathBuilder::finalize)
        .map_err(|_| Status::OUT_OF_RESOURCES)?;
    boot::load_image(
        boot::image_handle(),
        LoadImageSource::FromDevicePath {
            device_path: path,
            boot_policy: BootPolicy::ExactMatch,
        },
    )
}
