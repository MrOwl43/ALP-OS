// SPDX-License-Identifier: AGPL-3.0-or-later
//! ALP-OS Live (ADR 0006, 0007, 0009, 0010): the logic behind `alpctl live …`
//! and the console API of `alpd` (`docs/plans/live-alpha-api.md`).

/// The mount table. A path in it need not be UTF-8 (a disk's folder with an
/// old name): that must never make the whole table unreadable, which looked
/// like "nothing is mounted" (K033-03).
pub(crate) fn mountinfo() -> std::io::Result<String> {
    std::fs::read("/proc/self/mountinfo").map(|b| String::from_utf8_lossy(&b).into_owned())
}

pub mod admin;
pub mod archive;
pub mod backlight;
pub mod bin_files;
pub mod chain;
pub mod clock;
pub mod diskadd;
pub mod disks;
pub mod display;
pub mod enccopy;
pub mod events;
pub mod export;
pub mod fail;
pub mod fasthash;
pub mod filelist;
pub mod fileman;
pub mod format;
pub mod gallerylist;
pub mod gpu;
pub mod homephotos;
pub mod http;
pub mod immich;
pub mod immich_restore;
pub mod import;
pub mod importjob;
pub mod index;
pub mod job;
pub mod keyboard;
pub mod layout;
pub mod leftovers;
pub mod live;
pub mod logsave;
pub mod media;
pub mod name;
pub mod pairing;
pub mod phonekeys;
pub mod phonelogin;
pub mod pick;
pub mod plug;
pub mod pool;
pub mod poolcheck;
pub mod prefs;
pub mod publish;
pub mod qr;
pub mod reboot_schedule;
pub mod recovery;
pub mod repair;
pub mod scroll;
pub mod secret;
pub mod secret_move;
pub mod sound;
pub mod speedtest;
pub mod sysbackup;
pub mod target;
pub mod tls;
pub mod update;
pub mod userhome;
pub mod vault;
pub mod whose;
pub mod wifi;
pub mod wifidriver;
pub mod wipe;
pub mod within;
pub mod wordcheck;
pub mod work;
pub mod writing;

/// No secret in a log (ADR 0062): for `alpd` and `alpctl` too.
pub use alp_crypto::hide;
