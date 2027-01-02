// SPDX-License-Identifier: AGPL-3.0-or-later
//! What both start files need from the firmware.

use alloc::vec::Vec;

use uefi::boot::{
    self, LoadImageSource, OpenProtocolAttributes, OpenProtocolParams, ScopedProtocol,
};
use uefi::data_types::{CStr16, Handle};
use uefi::prelude::*;
use uefi::proto::device_path::DevicePath;
use uefi::proto::device_path::build::{DevicePathBuilder, media::FilePath};
use uefi::proto::loaded_image::LoadedImage;
use uefi::proto::{BootPolicy, ProtocolPointer};

extern crate alloc;

pub const SYSTEMD_BOOT: &CStr16 = cstr16!(r"\EFI\systemd\systemd-bootx64.efi");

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
