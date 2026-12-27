// SPDX-License-Identifier: AGPL-3.0-or-later
//! Graphics cards that could look at photos (ADR 0060). Only reading here:
//! which card is in the computer, what it needs, and what drives it now.
//! Installing is `alp_live::gpu`'s.

use std::fs;
use std::path::Path;

/// The NVIDIA driver this version of ALP-OS goes with: its kernel modules
/// are in the image, the rest is downloaded on the computer. The same
/// number as in `image/gpu/driver.lock`.
pub const NVIDIA_DRIVER: &str = "580.196.11";

/// `nvidia-cards.txt`: device id and name of each card that driver runs.
const NVIDIA_CARDS: &str = include_str!("nvidia-cards.txt");

/// What it takes to use a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Needs {
    /// NVIDIA's driver, installed on this computer.
    NvidiaDriver,
    /// Nothing: its driver is part of ALP-OS (AMD).
    Nothing,
    /// A card this version cannot use: an NVIDIA card older than the
    /// GTX 16 family, or newer than the driver.
    NotSupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    /// Its place on the PCI bus, `0000:01:00.0`.
    pub slot: String,
    /// `vendor:device`, lower case, e.g. `10de:2507`.
    pub pci_id: String,
    /// For display: `NVIDIA GeForce RTX 3050`.
    pub name: String,
    pub needs: Needs,
    /// The computer's start screen came from this card, so losing its
    /// driver loses the picture.
    pub first_screen: bool,
    /// The kernel driver that has it now.
    pub driver: Option<String>,
}

fn read(p: &Path) -> Option<String> {
    fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

fn nvidia_name(device: &str) -> Option<&'static str> {
    NVIDIA_CARDS
        .lines()
        .filter(|l| !l.starts_with('#'))
        .find_map(|l| l.split_once(' ').filter(|(d, _)| *d == device))
        .map(|(_, n)| n)
}

/// NVIDIA and AMD graphics cards on the PCI bus of `sys` (normally
/// `/sys`), in bus order.
#[must_use]
pub fn cards(sys: &Path) -> Vec<Card> {
    let bus = sys.join("bus/pci/devices");
    let mut slots: Vec<String> = fs::read_dir(&bus)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    slots.sort();
    slots
        .into_iter()
        .filter_map(|slot| {
            let dir = bus.join(&slot);
            // Display controllers: 0300 VGA, 0302 3D (a laptop's second
            // card), 0380 other.
            if !read(&dir.join("class"))?.starts_with("0x03") {
                return None;
            }
            let id = |f: &str| {
                read(&dir.join(f)).map(|s| s.trim_start_matches("0x").to_ascii_lowercase())
            };
            let (vendor, device) = (id("vendor")?, id("device")?);
            let (name, needs) = match vendor.as_str() {
                "10de" => match nvidia_name(&device) {
                    Some(n) => (format!("NVIDIA {n}"), Needs::NvidiaDriver),
                    None => ("NVIDIA".to_string(), Needs::NotSupported),
                },
                "1002" => ("AMD Radeon".to_string(), Needs::Nothing),
                _ => return None,
            };
            Some(Card {
                pci_id: format!("{vendor}:{device}"),
                name,
                needs,
                first_screen: read(&dir.join("boot_vga")).as_deref() == Some("1"),
                driver: fs::read_link(dir.join("driver"))
                    .ok()
                    .and_then(|l| l.file_name().map(|n| n.to_string_lossy().into_owned())),
                slot,
            })
        })
        .collect()
}

/// The one card ALP-OS uses: an NVIDIA card its driver runs, else an AMD
/// one. When there is neither, the first card it cannot use, to say so.
#[must_use]
pub fn pick(cards: &[Card]) -> Option<&Card> {
    [Needs::NvidiaDriver, Needs::Nothing, Needs::NotSupported]
        .iter()
        .find_map(|n| cards.iter().find(|c| c.needs == *n))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tree(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("alp-gpu-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(p.join("bus/pci/devices")).unwrap();
        p
    }

    fn device(sys: &Path, slot: &str, class: &str, id: (&str, &str), first: Option<&str>) {
        let d = sys.join("bus/pci/devices").join(slot);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("class"), format!("{class}\n")).unwrap();
        fs::write(d.join("vendor"), format!("0x{}\n", id.0)).unwrap();
        fs::write(d.join("device"), format!("0x{}\n", id.1)).unwrap();
        if let Some(b) = first {
            fs::write(d.join("boot_vga"), format!("{b}\n")).unwrap();
        }
    }

    #[test]
    fn finds_an_rtx_3050_beside_a_built_in_intel() {
        let s = tree("3050");
        device(&s, "0000:00:02.0", "0x030000", ("8086", "3e92"), Some("0"));
        device(&s, "0000:01:00.0", "0x030000", ("10de", "2507"), Some("1"));
        // Its sound device is not a card.
        device(&s, "0000:01:00.1", "0x040300", ("10de", "228e"), None);
        std::os::unix::fs::symlink(
            "../../../bus/pci/drivers/nouveau",
            s.join("bus/pci/devices/0000:01:00.0/driver"),
        )
        .unwrap();
        let c = cards(&s);
        assert_eq!(c.len(), 1, "{c:?}");
        assert_eq!(c[0].name, "NVIDIA GeForce RTX 3050");
        assert_eq!(c[0].needs, Needs::NvidiaDriver);
        assert_eq!(c[0].pci_id, "10de:2507");
        assert!(c[0].first_screen);
        assert_eq!(c[0].driver.as_deref(), Some("nouveau"));
    }

    #[test]
    fn older_nvidia_cards_are_named_as_not_supported() {
        let s = tree("1060");
        // GTX 1060 6GB (Pascal).
        device(&s, "0000:01:00.0", "0x030000", ("10de", "1c03"), Some("1"));
        let c = cards(&s);
        assert_eq!(c[0].needs, Needs::NotSupported);
        assert_eq!(pick(&c).unwrap().slot, "0000:01:00.0");
    }

    #[test]
    fn nvidia_first_then_amd_then_the_one_it_cannot_use() {
        let s = tree("pick");
        device(&s, "0000:01:00.0", "0x030000", ("10de", "1c03"), None);
        device(&s, "0000:02:00.0", "0x030000", ("1002", "73df"), None);
        assert_eq!(pick(&cards(&s)).unwrap().needs, Needs::Nothing);
        device(&s, "0000:03:00.0", "0x030200", ("10de", "1f06"), None);
        let c = cards(&s);
        assert_eq!(pick(&c).unwrap().name, "NVIDIA GeForce RTX 2060 SUPER");
        assert!(pick(&[]).is_none());
        assert!(cards(&s.join("nothing")).is_empty());
    }

    #[test]
    fn the_card_list_is_the_drivers() {
        assert!(NVIDIA_CARDS.lines().next().unwrap().contains(NVIDIA_DRIVER));
        let ids: Vec<&str> = NVIDIA_CARDS
            .lines()
            .filter(|l| !l.starts_with('#'))
            .map(|l| l.split_once(' ').unwrap().0)
            .collect();
        assert!(ids.len() > 200);
        for i in &ids {
            assert!(
                i.len() == 4
                    && i.bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            );
        }
        let mut u = ids.clone();
        u.sort_unstable();
        u.dedup();
        assert_eq!(u.len(), ids.len());
    }
}
