// SPDX-License-Identifier: AGPL-3.0-or-later
//! Wi-Fi chips whose driver files may not be shipped in the image (ADR
//! 0042). Only reading here: which known chip is in the computer and
//! whether its files were installed. The download and install are alpd's.
//!
//! The list is small on purpose: a chip goes in only once its source and
//! limits were checked (ADR 0042, "Facts").

use std::fs;
use std::path::Path;

/// Where installed firmware lives: the state partition, never the
/// read-only system (ADR 0042 item 2).
pub const FIRMWARE_DIR: &str = "/var/lib/alp/firmware";

/// One chip ALP-OS knows how to give a driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    /// PCI `vendor:device`, lower case, as in `/sys/bus/pci/devices/*/`.
    pub pci_id: &'static str,
    /// For display: maker and chip.
    pub name: &'static str,
    /// The plan alpd runs for it (`b43` for now).
    pub plan: &'static str,
    /// Plain words on what works with it.
    pub limits: &'static str,
}

/// Checked chips (ADR 0042).
pub const KNOWN: &[Known] = &[Known {
    pci_id: "14e4:4331",
    name: "Broadcom BCM4331",
    plan: "b43",
    limits: "2.4 GHz only",
}];

/// A known chip found in this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub chip: Known,
    /// Its files were installed by ALP-OS (a marker beside them).
    pub installed: bool,
}

/// The marker alpd writes once a plan's files are in place and checked.
pub fn marker(firmware_dir: &Path, plan: &str) -> std::path::PathBuf {
    firmware_dir.join(format!(".installed-{plan}"))
}

/// Known chips on the PCI bus of `sys` (normally `/sys`), with their
/// install state read from `firmware_dir`.
pub fn found(sys: &Path, firmware_dir: &Path) -> Vec<Found> {
    let pci = sys.join("bus/pci/devices");
    let mut ids: Vec<String> = fs::read_dir(&pci)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let dir = e.path();
            let id = |f: &str| {
                fs::read_to_string(dir.join(f))
                    .ok()
                    .map(|s| s.trim().trim_start_matches("0x").to_ascii_lowercase())
            };
            Some(format!("{}:{}", id("vendor")?, id("device")?))
        })
        .collect();
    ids.sort();
    ids.dedup();
    KNOWN
        .iter()
        .filter(|k| ids.iter().any(|i| i == k.pci_id))
        .map(|k| Found {
            chip: *k,
            installed: marker(firmware_dir, k.plan).is_file(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tree(tag: &str) -> PathBuf {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("alp-wifi-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn chip(root: &Path, slot: &str, vendor: &str, device: &str) {
        let d = root.join("sys/bus/pci/devices").join(slot);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("vendor"), format!("{vendor}\n")).unwrap();
        fs::write(d.join("device"), format!("{device}\n")).unwrap();
    }

    #[test]
    fn finds_a_bcm4331_and_its_state() {
        let r = tree("found");
        chip(&r, "0000:02:00.0", "0x14e4", "0x4331");
        chip(&r, "0000:00:02.0", "0x8086", "0x0126");
        let fw = r.join("fw");
        let f = found(&r.join("sys"), &fw);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].chip.name, "Broadcom BCM4331");
        assert!(!f[0].installed);
        fs::create_dir_all(&fw).unwrap();
        fs::write(marker(&fw, "b43"), "").unwrap();
        assert!(found(&r.join("sys"), &fw)[0].installed);
    }

    #[test]
    fn nothing_for_other_chips_or_no_sysfs() {
        let r = tree("none");
        chip(&r, "0000:03:00.0", "0x8086", "0x24fd");
        assert!(found(&r.join("sys"), &r.join("fw")).is_empty());
        assert!(found(&r.join("nothing"), &r.join("fw")).is_empty());
    }

    #[test]
    fn known_ids_are_lower_case_vendor_device() {
        for k in KNOWN {
            let (v, d) = k.pci_id.split_once(':').unwrap();
            assert_eq!(v.len(), 4);
            assert_eq!(d.len(), 4);
            assert_eq!(k.pci_id, k.pci_id.to_ascii_lowercase());
        }
    }
}
