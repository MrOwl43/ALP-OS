// SPDX-License-Identifier: AGPL-3.0-or-later
//! `EFI/BOOT/BOOTX64.EFI`: the first file of a start. It starts the menu
//! (rEFInd) in the size that fits the screen (ADR 0108); rEFInd has one
//! size for all. Whatever is not as expected starts the usual menu; when the menu
//! does not start or ends with an error, ALP-OS starts.
#![cfg_attr(target_os = "uefi", no_main, no_std)]

#[cfg(target_os = "uefi")]
mod start {
    use alp_start::firmware::{self, look_at};
    use alp_start::{NO_MENU, settings};
    use uefi::boot;
    use uefi::data_types::{CStr16, CString16, Handle};
    use uefi::prelude::*;
    use uefi::proto::console::gop::GraphicsOutput;
    use uefi::proto::loaded_image::LoadedImage;
    use uefi::proto::media::file::{File, FileAttribute, FileMode};
    use uefi::proto::media::fs::SimpleFileSystem;

    const MENU: &CStr16 = cstr16!(r"\EFI\BOOT\refind_x64.efi");

    #[entry]
    fn main() -> Status {
        // Lives until the menu ends: rEFInd reads it in place.
        let said = options();
        let menu = firmware::load(MENU).and_then(|menu| {
            if let Some(o) = &said {
                tell(menu, o);
            }
            boot::start_image(menu)
        });
        // The ALP-OS icon's program first: it knows the older Macs.
        let start = |file| firmware::load(file).and_then(boot::start_image);
        let done = menu
            .or_else(|_| {
                firmware::say_way(NO_MENU);
                start(firmware::ALP_START)
            })
            .or_else(|_| start(firmware::SYSTEMD_BOOT));
        match done {
            Ok(()) => Status::SUCCESS,
            Err(e) => e.status(),
        }
    }

    /// rEFInd's words for other settings than `refind.conf`: " -c <file>"
    /// after its own name.
    fn options() -> Option<CString16> {
        let settings = settings(screen(), there)?;
        CString16::try_from(alloc::format!("refind -c {settings}").as_str()).ok()
    }

    fn screen() -> Option<(usize, usize)> {
        let screen = boot::get_handle_for_protocol::<GraphicsOutput>().ok()?;
        let screen = look_at::<GraphicsOutput>(screen).ok()?;
        Some(screen.current_mode_info().resolution())
    }

    /// Whether the file stands beside the menu and can be read to its end:
    /// for one that it cannot read, rEFInd waits for a key.
    fn there(name: &str) -> bool {
        let open = || -> uefi::Result {
            let path = CString16::try_from(alloc::format!(r"\EFI\BOOT\{name}").as_str())
                .map_err(|_| Status::INVALID_PARAMETER)?;
            let mut disk = look_at::<SimpleFileSystem>(firmware::own_disk()?)?;
            let mut file = disk
                .open_volume()?
                .open(&path, FileMode::Read, FileAttribute::empty())?
                .into_regular_file()
                .ok_or(Status::NOT_FOUND)?;
            let mut part = alloc::vec![0; 64 * 1024];
            while file.read(&mut part).map_err(|e| e.status())? > 0 {}
            Ok(())
        };
        open().is_ok()
    }

    #[allow(unsafe_code)]
    fn tell(menu: Handle, options: &CString16) {
        let Ok(mut menu) = look_at::<LoadedImage>(menu) else {
            return;
        };
        let bytes = options.as_bytes();
        let Ok(size) = u32::try_from(bytes.len()) else {
            return;
        };
        // SAFETY: `options` is kept by main() until the menu has ended.
        unsafe { menu.set_load_options(bytes.as_ptr(), size) };
    }
}

#[cfg(target_os = "uefi")]
extern crate alloc;

#[cfg(not(target_os = "uefi"))]
fn main() {
    eprintln!("alp-menu runs in the computer's firmware (target x86_64-unknown-uefi)");
}
