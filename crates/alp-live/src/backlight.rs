// SPDX-License-Identifier: AGPL-3.0-or-later
//! The brightness of the computer's own screen (ADR 0059): the kernel's
//! `/sys/class/backlight`. Only a built-in screen (laptop, all-in-one) has
//! one; a monitor on a cable has its own buttons, so there `state.display`
//! says there is nothing to set, also when the firmware offers a control
//! that moves nothing (some desktop computers do).
//!
//! What is written is a whole number worked out from a checked percentage,
//! into a file found by listing the kernel's own folder: nothing from a
//! request reaches a path.

use std::fs;
use std::path::{Path, PathBuf};

/// The lowest brightness offered, in percent: darker, and a person may not
/// find the way back on the screen.
pub const LOWEST: u8 = 10;

const BACKLIGHT: &str = "/sys/class/backlight";
const DRM: &str = "/sys/class/drm";

/// A percentage the person may choose.
pub fn percent_ok(p: u64) -> Option<u8> {
    u8::try_from(p).ok().filter(|p| (LOWEST..=100).contains(p))
}

fn number(p: &Path) -> Option<u64> {
    fs::read_to_string(p).ok()?.trim().parse().ok()
}

/// A connector the kernel uses only for a built-in panel.
fn built_in(connector: &str) -> bool {
    // "card1-eDP-1", "card0-LVDS-1", "card0-DSI-1".
    connector
        .split_once('-')
        .is_some_and(|(_, k)| ["eDP-", "LVDS-", "DSI-"].iter().any(|p| k.starts_with(p)))
}

fn panel_in(drm: &Path) -> bool {
    fs::read_dir(drm).is_ok_and(|d| {
        d.filter_map(Result::ok).any(|e| {
            e.file_name().to_str().is_some_and(built_in)
                && fs::read_to_string(e.path().join("status"))
                    .is_ok_and(|s| s.trim() == "connected")
        })
    })
}

/// The control to use when there are several: the firmware's, then the
/// platform's, then the graphics chip's own (the kernel's advice,
/// Documentation/ABI/stable/sysfs-class-backlight).
fn control_in(root: &Path) -> Option<PathBuf> {
    let mut all: Vec<(u8, PathBuf)> = fs::read_dir(root)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| number(&p.join("max_brightness")).is_some_and(|m| m > 0))
        .map(|p| {
            let kind = fs::read_to_string(p.join("type")).unwrap_or_default();
            let rank = match kind.trim() {
                "firmware" => 0,
                "platform" => 1,
                _ => 2,
            };
            (rank, p)
        })
        .collect();
    all.sort();
    all.into_iter().next().map(|(_, p)| p)
}

fn get_in(root: &Path, drm: &Path) -> Option<u8> {
    if !panel_in(drm) {
        return None;
    }
    let c = control_in(root)?;
    let max = number(&c.join("max_brightness")).filter(|m| *m > 0)?;
    let now = number(&c.join("brightness"))?.min(max);
    u8::try_from((now * 100 + max / 2) / max).ok()
}

fn set_in(root: &Path, drm: &Path, percent: u8) -> Result<(), String> {
    if !panel_in(drm) {
        return Err("no built-in screen".into());
    }
    let c = control_in(root).ok_or("no brightness control")?;
    let max = number(&c.join("max_brightness")).ok_or("no highest value")?;
    let p = u64::from(percent.clamp(LOWEST, 100));
    // Rounded, but never under the lowest that is still seen.
    let raw = ((max * p + 50) / 100)
        .max((max * u64::from(LOWEST)).div_ceil(100))
        .clamp(1, max.max(1));
    fs::write(c.join("brightness"), raw.to_string()).map_err(|e| e.to_string())
}

/// The brightness now, in percent; None: this computer's screen has none
/// that can be set from here.
pub fn get() -> Option<u8> {
    get_in(Path::new(BACKLIGHT), Path::new(DRM))
}

/// Sets it (never below [`LOWEST`]).
pub fn set(percent: u8) -> Result<(), String> {
    set_in(Path::new(BACKLIGHT), Path::new(DRM), percent)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(PathBuf);

    impl Fake {
        fn new(name: &str) -> Self {
            let d =
                std::env::temp_dir().join(format!("alp-backlight-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(d.join("backlight")).unwrap();
            fs::create_dir_all(d.join("drm")).unwrap();
            Fake(d)
        }
        fn screen(&self, connector: &str, status: &str) -> &Self {
            let p = self.0.join("drm").join(connector);
            fs::create_dir_all(&p).unwrap();
            fs::write(p.join("status"), format!("{status}\n")).unwrap();
            self
        }
        fn control(&self, name: &str, kind: &str, max: u64, now: u64) -> &Self {
            let p = self.0.join("backlight").join(name);
            fs::create_dir_all(&p).unwrap();
            fs::write(p.join("type"), format!("{kind}\n")).unwrap();
            fs::write(p.join("max_brightness"), format!("{max}\n")).unwrap();
            fs::write(p.join("brightness"), format!("{now}\n")).unwrap();
            self
        }
        fn raw(&self, name: &str) -> String {
            fs::read_to_string(self.0.join("backlight").join(name).join("brightness")).unwrap()
        }
        fn get(&self) -> Option<u8> {
            get_in(&self.0.join("backlight"), &self.0.join("drm"))
        }
        fn set(&self, p: u8) -> Result<(), String> {
            set_in(&self.0.join("backlight"), &self.0.join("drm"), p)
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_laptop_is_read_and_set_in_percent() {
        let f = Fake::new("laptop");
        f.screen("card1-eDP-1", "connected")
            .control("intel_backlight", "raw", 19_393, 9_697);
        assert_eq!(f.get(), Some(50));
        f.set(70).unwrap();
        assert_eq!(f.raw("intel_backlight"), "13575");
        assert_eq!(f.get(), Some(70));
        // Never dark enough to lose the screen, never above the highest.
        f.set(0).unwrap();
        assert_eq!(f.get(), Some(10));
        f.set(255).unwrap();
        assert_eq!(f.raw("intel_backlight"), "19393");
        assert_eq!(f.get(), Some(100));
    }

    #[test]
    fn few_steps_never_reach_zero() {
        let f = Fake::new("steps");
        f.screen("card0-LVDS-1", "connected")
            .control("acpi_video0", "firmware", 4, 4);
        f.set(10).unwrap();
        assert_eq!(f.raw("acpi_video0"), "1");
        let f = Fake::new("steps14");
        f.screen("card0-LVDS-1", "connected")
            .control("acpi_video0", "firmware", 14, 14);
        f.set(10).unwrap();
        assert_eq!(f.raw("acpi_video0"), "2");
    }

    #[test]
    fn the_firmwares_control_goes_first() {
        let f = Fake::new("two");
        f.screen("card0-eDP-1", "connected")
            .control("aaa_raw", "raw", 100, 10)
            .control("zzz_fw", "firmware", 100, 90);
        assert_eq!(f.get(), Some(90));
    }

    #[test]
    fn a_desktop_computer_has_nothing_to_set() {
        // Its firmware offers a control, but the screen is on a cable.
        let f = Fake::new("desktop");
        f.screen("card0-HDMI-A-1", "connected")
            .screen("card0-eDP-1", "disconnected")
            .control("acpi_video0", "firmware", 100, 50);
        assert_eq!(f.get(), None);
        assert!(f.set(50).is_err());
        assert_eq!(f.raw("acpi_video0"), "50\n", "not touched");
        let none = Fake::new("none");
        none.screen("card0-eDP-1", "connected");
        assert_eq!(none.get(), None);
        assert!(none.set(50).is_err());
    }

    #[test]
    fn only_listed_percentages() {
        assert_eq!(percent_ok(10), Some(10));
        assert_eq!(percent_ok(100), Some(100));
        for bad in [0, 9, 101, 266, u64::MAX] {
            assert_eq!(percent_ok(bad), None, "{bad}");
        }
    }
}
