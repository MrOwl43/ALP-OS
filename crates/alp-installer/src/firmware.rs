// SPDX-License-Identifier: AGPL-3.0-or-later
//! The firmware's start entries after an install (ADR 0088).
//!
//! `bootctl install` puts the new disk's entry first in the firmware's order,
//! but some firmware puts a USB stick before everything. `BootNext` names the
//! entry for the next start only, so the first restart goes to the new disk
//! even with the start stick still in. The order itself stays as bootctl left
//! it: a person may have chosen it.

use std::fs;
use std::io::Write;
use std::path::Path;

/// The "global variable" vendor of the UEFI specification.
const GLOBAL: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";
/// Kept over a restart, seen by the firmware and by the system.
const ATTRIBUTES: [u8; 4] = [7, 0, 0, 0];
const ACTIVE: u32 = 1;

/// What the firmware will do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// The new disk is first.
    First,
    /// It has an entry, but another one comes before it.
    Later,
    /// The firmware kept no entry: it looks for a start file by itself.
    NoEntry,
}

/// Find the entry of the start partition `esp` (its partition UUID) and name
/// it for the next start. The second value says whether that was written.
pub fn start_next(sys: &Path, esp: &str) -> (Order, std::io::Result<()>) {
    let vars = sys.join("firmware/efi/efivars");
    let read = |name: &str| -> Option<Vec<u8>> {
        let v = fs::read(vars.join(format!("{name}-{GLOBAL}"))).ok()?;
        v.get(ATTRIBUTES.len()..).map(<[u8]>::to_vec)
    };
    let none = (Order::NoEntry, Ok(()));
    let (Some(guid), Some(order)) = (guid_bytes(esp), read("BootOrder")) else {
        return none;
    };
    let order: Vec<u16> = order
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    let ours = |n: &u16| read(&format!("Boot{n:04X}")).is_some_and(|o| starts_from(&o, &guid));
    let Some(at) = order.iter().position(ours) else {
        return none;
    };
    let mut value = ATTRIBUTES.to_vec();
    value.extend(order[at].to_le_bytes());
    // One write with the attributes in front; never truncated first, which
    // efivarfs would take for a value of its own.
    let written = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(vars.join(format!("BootNext-{GLOBAL}")))
        .and_then(|mut f| f.write_all(&value));
    let place = if at == 0 { Order::First } else { Order::Later };
    (place, written)
}

/// Whether a load option (UEFI 2.10, 3.1.3) is switched on and starts from
/// the partition: a hard drive node (type 4, subtype 1, 42 bytes) with the
/// partition's GUID as its signature.
fn starts_from(option: &[u8], guid: &[u8; 16]) -> bool {
    let (Some(attributes), Some(len)) = (option.first_chunk::<4>(), option.get(4..6)) else {
        return false;
    };
    if u32::from_le_bytes(*attributes) & ACTIVE == 0 {
        return false;
    }
    let len = usize::from(u16::from_le_bytes([len[0], len[1]]));
    // The name ends with a zero character.
    let name = option.get(6..).unwrap_or_default().as_chunks::<2>().0;
    let Some(end) = name.iter().position(|c| *c == [0, 0]) else {
        return false;
    };
    let from = 6 + (end + 1) * 2;
    let mut path = option.get(from..from + len).unwrap_or_default();
    while let [kind, sub, a, b, ..] = *path {
        let len = usize::from(u16::from_le_bytes([a, b]));
        let (Some(node), Some(rest)) = (path.get(..len), path.get(len..)) else {
            return false;
        };
        if (kind, sub, len) == (4, 1, 42) && node[24..40] == *guid && node[41] == 2 {
            return true;
        }
        if len < 4 {
            return false;
        }
        path = rest;
    }
    false
}

/// A GUID as the firmware stores it: the first three groups little endian.
fn guid_bytes(uuid: &str) -> Option<[u8; 16]> {
    let hex: String = uuid.chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 || !hex.is_ascii() {
        return None;
    }
    let mut b = [0u8; 16];
    for (i, x) in b.iter_mut().enumerate() {
        *x = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    b[..4].reverse();
    b[4..6].reverse();
    b[6..8].reverse();
    Some(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const NEW: &str = "0f1e2d3c-4b5a-4978-8695-a4b3c2d1e0f9";
    const STICK: &str = "11111111-2222-3333-4444-555555555555";

    struct Firmware(PathBuf);
    impl Drop for Firmware {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    impl Firmware {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("alp-fw-{name}-{}", std::process::id()));
            fs::create_dir_all(d.join("firmware/efi/efivars")).unwrap();
            Self(d)
        }
        fn file(&self, name: &str) -> PathBuf {
            self.0.join(format!("firmware/efi/efivars/{name}-{GLOBAL}"))
        }
        fn set(&self, name: &str, data: &[u8]) {
            fs::write(self.file(name), [&ATTRIBUTES[..], data].concat()).unwrap();
        }
        fn next(&self) -> Option<Vec<u8>> {
            fs::read(self.file("BootNext")).ok()
        }
    }

    fn option(active: bool, name: &str, uuid: &str) -> Vec<u8> {
        let mut disk = vec![4, 1, 42, 0];
        disk.extend([1, 0, 0, 0]);
        disk.extend([0u8; 16]);
        disk.extend(guid_bytes(uuid).unwrap());
        disk.extend([2, 2]);
        // The disk's own node before it, as some firmware writes it.
        let path = [&[1, 1, 6, 0, 0, 0][..], &disk, &[0x7f, 0xff, 4, 0]].concat();
        let mut o = u32::from(active).to_le_bytes().to_vec();
        o.extend(u16::try_from(path.len()).unwrap().to_le_bytes());
        for u in name.encode_utf16().chain([0]) {
            o.extend(u.to_le_bytes());
        }
        o.extend(path);
        o
    }

    #[test]
    fn the_next_start_goes_to_the_new_disk() {
        let f = Firmware::new("next");
        f.set("BootOrder", &[1, 0, 0x0a, 0]);
        f.set("Boot0001", &option(true, "USB", STICK));
        f.set("Boot000A", &option(true, "Linux Boot Manager", NEW));
        let (order, written) = start_next(&f.0, NEW);
        written.unwrap();
        assert_eq!(order, Order::Later);
        assert_eq!(f.next().unwrap(), [7, 0, 0, 0, 0x0a, 0]);
        // Said once before for another entry: replaced, nothing left over.
        f.set("BootNext", &[1, 0]);
        f.set("BootOrder", &[0x0a, 0, 1, 0]);
        assert_eq!(start_next(&f.0, &NEW.to_uppercase()).0, Order::First);
        assert_eq!(f.next().unwrap(), [7, 0, 0, 0, 0x0a, 0]);
        // The order is not touched.
        assert_eq!(fs::read(f.file("BootOrder")).unwrap()[4..], [0x0a, 0, 1, 0]);
    }

    #[test]
    fn without_a_usable_entry_nothing_is_written() {
        let f = Firmware::new("none");
        assert_eq!(start_next(&f.0, NEW).0, Order::NoEntry);
        f.set("BootOrder", &[1, 0, 2, 0, 3, 0, 9, 0]);
        f.set("Boot0001", &option(true, "USB", STICK));
        f.set("Boot0002", &option(false, "switched off", NEW));
        let cut = option(true, "cut", NEW);
        f.set("Boot0003", &cut[..cut.len() - 20]);
        assert_eq!(start_next(&f.0, NEW).0, Order::NoEntry);
        assert_eq!(start_next(&f.0, "").0, Order::NoEntry);
        assert!(f.next().is_none());
        // Broken options of every length are only refused.
        let good = option(true, "x", NEW);
        for n in 0..good.len() {
            starts_from(&good[..n], &guid_bytes(NEW).unwrap());
        }
        assert!(!starts_from(
            &[1, 0, 0, 0, 4, 0, 0, 0, 9, 9, 0, 0],
            &guid_bytes(NEW).unwrap()
        ));
    }
}
