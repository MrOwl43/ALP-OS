// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a disk says about itself (demo 0.28, the table on Backup Disk;
//! ADR 0059), in the words shown. A value the disk does not give is not in
//! the table: never a "0" that nobody measured.

use serde_json::Value;

use crate::i18n::Texts;
use crate::model::home::size;

/// From one disk of `GET live/disks`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Facts {
    pub hours: Option<u64>,
    pub damaged: Option<u64>,
    pub asleep: bool,
    /// An SSD, in a USB case or not.
    pub ssd: bool,
    /// A USB stick or a card.
    pub stick: bool,
    /// `usb`, `sata`, `nvme`; "" when not one of them.
    pub link: String,
    pub mbps: Option<u64>,
    /// The USB disk says that it has only USB 2. None: not known.
    pub usb2_only: Option<bool>,
    /// Room left, while ALP-OS has the disk open.
    pub free: Option<u64>,
    /// No files on it. None: ALP-OS has not looked.
    pub empty: Option<bool>,
}

impl Facts {
    pub fn from_json(d: &Value) -> Self {
        Facts {
            hours: d["hours"].as_u64(),
            damaged: d["damaged"].as_u64(),
            asleep: d["asleep"] == true,
            ssd: d["ssd"] == true,
            stick: d["stick"] == true,
            link: match d["link"]["kind"].as_str() {
                Some(k @ ("usb" | "sata" | "nvme")) => k.to_string(),
                _ => String::new(),
            },
            mbps: d["link"]["mbps"].as_u64(),
            usb2_only: d["link"]["usb2_only"].as_bool(),
            free: d["free_bytes"].as_u64(),
            empty: d["empty"].as_bool(),
        }
    }

    /// "USB, 5 Gbit/s".
    fn connection(&self, t: &Texts) -> Option<String> {
        let kind = match self.link.as_str() {
            "usb" => "USB",
            "sata" => "SATA",
            "nvme" => "NVMe",
            _ => return None,
        };
        Some(match self.mbps {
            Some(m) if m >= 1000 => {
                let g = (m as f64 / 100.0).round() / 10.0;
                format!("{kind}, {g} Gbit/s")
            }
            // Slow because of the disk or of the socket: only one of them is
            // easy to mend (owner, 0.3.65).
            Some(m) if self.link == "usb" => {
                let why = match self.usb2_only {
                    Some(true) if m == 480 => "dh.slow.disk",
                    Some(false) => "dh.slow.socket",
                    _ => "dh.slow",
                };
                format!("{kind}, {m} Mbit/s. {}", t.t(why))
            }
            Some(m) => format!("{kind}, {m} Mbit/s"),
            None => kind.to_string(),
        })
    }

    /// "1.2 TB free".
    pub fn room(&self, t: &Texts) -> Option<String> {
        self.free.map(|f| t.fill("dh.free", &[("size", &size(f))]))
    }
}

/// "4,210".
fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Text key of what the disk is. alpd calls ALP-OS's own disk "stick" also
/// where it is installed on a disk inside the computer.
pub fn kind_key(d: &crate::set::DiskItem) -> &'static str {
    match d.kind.as_str() {
        "stick" if matches!(d.facts.link.as_str(), "nvme" | "sata") => "disks.kind.internal",
        "stick" => "disks.kind.stick",
        "internal" => "disks.kind.internal",
        _ => "disks.kind.external",
    }
}

/// The drawing for what the disk is.
pub fn icon(d: &crate::set::DiskItem) -> &'static str {
    match kind_key(d) {
        "disks.kind.internal" if d.facts.ssd => "alp:ssd",
        "disks.kind.internal" => "alp:hdd",
        "disks.kind.stick" => "alp:usb",
        _ if d.facts.stick => "alp:usb",
        _ if d.facts.ssd => "alp:extssd",
        _ => "alp:exthdd",
    }
}

/// One block of the bar in the Disk manager (demo 0.28 `PT`): its words, its
/// share of the disk and its colour.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub words: String,
    pub weight: u64,
    pub color: &'static str,
}

const FREE: &str = "#555555";

/// What is on the disk, in the demo's words and colours. Room is shown only
/// where it is known; a disk with one part and no figure is that part.
pub fn blocks(t: &Texts, d: &crate::set::DiskItem) -> Vec<Block> {
    let block = |key: &str, weight: u64, color: &'static str| Block {
        words: t.t(key),
        weight,
        color,
    };
    let used = |all: u64| d.facts.free.map(|f| (all.saturating_sub(f), f.min(all)));
    let size = d.size_bytes.max(1);
    let one = match d.role.as_str() {
        "backup" => Some(("dm.archive", "#57e389")),
        "system" => Some(("dm.system", "#62a0ea")),
        _ => None,
    };
    if let Some((key, color)) = one {
        return match used(size) {
            Some((u, f)) => vec![block(key, u, color), block("dm.free", f, FREE)],
            None => vec![block(key, size, color)],
        };
    }
    if d.parts.is_empty() || d.facts.empty == Some(true) {
        return vec![block("dm.empty", size, FREE)];
    }
    let kind = |p: &crate::set::Part| match p.fs.to_ascii_lowercase().as_str() {
        "apfs" | "hfsplus" | "hfs" => ("dm.mac", "#c061cb"),
        "vfat" if p.size_bytes < 2 << 30 && d.parts.len() > 1 => ("dm.start", "#8ff0b3"),
        "" => ("dm.other", "#62a0ea"),
        _ => ("dm.files", "#f5c211"),
    };
    let mut v: Vec<Block> = d
        .parts
        .iter()
        .map(|p| {
            let (key, color) = kind(p);
            block(key, p.size_bytes, color)
        })
        .collect();
    let parts: u64 = v.iter().map(|b| b.weight).sum();
    if let ([only], Some((u, f))) = (&mut v[..], used(parts)) {
        only.weight = u;
        v.push(block("dm.free", f, FREE));
    } else if size.saturating_sub(parts) > size / 100 {
        v.push(block("dm.empty", size - parts, FREE));
    }
    v
}

/// How many of the bar's hundred columns each block gets: its share, at
/// least one, and the last block what is left. Many small partitions (a
/// computer's own Windows disk has five or six) are taken from the widest.
/// With very many blocks the bar gets more columns than a hundred.
pub fn columns(blocks: &[Block]) -> Vec<i32> {
    let total = blocks.iter().map(|b| b.weight).sum::<u64>().max(1) as f64;
    let mut v: Vec<i32> = blocks
        .iter()
        .map(|b| ((b.weight as f64 * 100.0 / total).round() as i32).max(1))
        .collect();
    let rest = 100 - v.iter().sum::<i32>();
    if let Some(widest) = v.iter_mut().max() {
        *widest = (*widest + rest).max(1);
    }
    v
}

/// What is on the disk in a word, for the table.
pub fn contents(t: &Texts, d: &crate::set::DiskItem) -> String {
    let mut v: Vec<String> = Vec::new();
    for b in blocks(t, d) {
        if b.color != FREE && !v.contains(&b.words) {
            v.push(b.words);
        }
    }
    if v.is_empty() {
        return t.t("dm.empty");
    }
    v.join(", ")
}

/// One row of the table: its name and its value.
pub type Row = (String, String);

/// The table, in the demo's order. Health comes first and is a chip:
/// (`healthy`, `wear`, `failing`) or None.
pub fn table(t: &Texts, d: &crate::set::DiskItem) -> Vec<Row> {
    let f = &d.facts;
    let mut rows = Vec::new();
    let mut add = |key: &str, v: Option<String>| {
        if let Some(v) = v {
            rows.push((t.t(key), v));
        }
    };
    add(
        "disks.temp",
        d.temperature_c
            .map(|c| t.fill("disks.temp.v", &[("n", &format!("{}", c.round() as i64))])),
    );
    add(
        "dh.hours",
        f.hours.map(|h| {
            if h == 1 {
                t.t("dh.hour.v")
            } else {
                t.fill("dh.hours.v", &[("n", &thousands(h))])
            }
        }),
    );
    add("dh.damaged", f.damaged.map(thousands));
    add("dh.link", f.connection(t));
    rows
}

/// The line under the table, when the values need one.
pub fn note(t: &Texts, d: &crate::set::DiskItem) -> Option<String> {
    match (d.facts.asleep, d.health.is_some()) {
        (true, true) => Some(t.t("dh.asleep")),
        (true, false) => Some(t.t("dh.asleep.none")),
        (false, false) => Some(t.t("dh.none")),
        (false, true) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn texts() -> Texts {
        Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap()
    }

    fn disk(more: Value) -> crate::set::DiskItem {
        let mut d = json!({"id": "a", "name": "sda", "model": "WD", "kind": "external",
            "role": "backup", "size_bytes": 1, "parts": []});
        for (k, v) in more.as_object().unwrap() {
            d[k] = v.clone();
        }
        crate::set::disks(&json!({ "disks": [d] })).remove(0)
    }

    #[test]
    fn the_bar_shows_only_what_is_known() {
        let t = texts();
        let words = |d: &crate::set::DiskItem| -> Vec<String> {
            blocks(&t, d).into_iter().map(|b| b.words).collect()
        };
        let d = disk(json!({"size_bytes": 1000, "free_bytes": 620}));
        let b = blocks(&t, &d);
        assert_eq!((b[0].words.as_str(), b[0].weight), ("ALP-Archive", 380));
        assert_eq!((b[1].words.as_str(), b[1].weight), ("Free", 620));
        assert_eq!(contents(&t, &d), "ALP-Archive");
        // Not open: no figure, no "Free".
        assert_eq!(words(&disk(json!({"size_bytes": 1000}))), ["ALP-Archive"]);
        let other = |parts: Value, free: Value| {
            disk(json!({"role": "other", "size_bytes": 1000, "parts": parts, "free_bytes": free}))
        };
        assert_eq!(words(&other(json!([]), json!(null))), ["Empty"]);
        assert_eq!(contents(&t, &other(json!([]), json!(null))), "Empty");
        let one = json!([{"fs": "exfat", "size_bytes": 1000}]);
        assert_eq!(words(&other(one.clone(), json!(null))), ["Files"]);
        assert_eq!(words(&other(one.clone(), json!(200))), ["Files", "Free"]);
        let none = disk(json!({"role": "other", "parts": one, "empty": true, "free_bytes": 990}));
        assert_eq!(contents(&t, &none), "Empty");
        let two = json!([{"fs": "vfat", "size_bytes": 100}, {"fs": "ntfs", "size_bytes": 600}]);
        assert_eq!(
            words(&other(two.clone(), json!(5))),
            ["Start files", "Files", "Empty"]
        );
        assert_eq!(contents(&t, &other(two, json!(5))), "Start files, Files");
    }

    #[test]
    fn the_bar_has_room_for_every_partition() {
        let bar = |w: &[u64]| {
            let b: Vec<Block> = w
                .iter()
                .map(|&weight| Block {
                    words: String::new(),
                    weight,
                    color: FREE,
                })
                .collect();
            columns(&b)
        };
        // A computer's own disk: start files, reserved, Windows, two recovery.
        let v = bar(&[100, 16, 475_000, 990, 1_400]);
        assert_eq!(v, [1, 1, 96, 1, 1]);
        assert_eq!(bar(&[380, 620]), [38, 62]);
        assert_eq!(bar(&[1]), [100]);
        assert_eq!(bar(&[0, 0]), [1, 99]);
        assert_eq!(bar(&[]), Vec::<i32>::new());
        for n in [3, 7, 60, 128] {
            let v = bar(&vec![1; n]);
            assert!(v.iter().all(|c| *c >= 1) && v.iter().sum::<i32>() >= 100.min(n as i32));
        }
    }

    #[test]
    fn rename_changes_the_largest_part_of_a_free_external_disk() {
        let parts = json!([{"fs": "vfat", "size_bytes": 1, "partuuid": "a"},
            {"fs": "exfat", "size_bytes": 9, "partuuid": "b"},
            {"fs": "apfs", "size_bytes": 99, "partuuid": "c"}]);
        let d = disk(json!({"role": "other", "parts": parts}));
        assert_eq!(d.rename_part().unwrap().partuuid, "b");
        for no in [
            json!({"lock": "open"}),
            json!({"kind": "internal", "lock": null}),
        ] {
            let mut j = json!({"role": "other", "parts": parts});
            for (k, v) in no.as_object().unwrap() {
                j[k] = v.clone();
            }
            assert_eq!(disk(j).rename_part(), None);
        }
        use crate::set::new_name_ok;
        assert!(new_name_ok("Holiday 26", "exfat"));
        assert!(!new_name_ok("twelve chars", "exfat") && new_name_ok("twelve chars", "ntfs"));
        for bad in ["", " ", "-a", "a/b", "ä"] {
            assert!(!new_name_ok(bad, "ext4"), "{bad}");
        }
    }

    #[test]
    fn the_demos_table() {
        let t = texts();
        let d = disk(
            json!({"health": "healthy", "temperature_c": 38, "hours": 4210, "damaged": 0,
            "asleep": false, "link": {"kind": "usb", "mbps": 5000}, "free_bytes": 1_200_000_000_000u64}),
        );
        let rows = table(&t, &d);
        let rows: Vec<(&str, &str)> = rows.iter().map(|r| (r.0.as_str(), r.1.as_str())).collect();
        assert_eq!(
            rows,
            [
                ("Temperature", "38 °C"),
                ("Power-on time", "4,210 hours"),
                ("Damaged areas", "0"),
                ("Connection", "USB, 5 Gbit/s"),
            ]
        );
        assert_eq!(note(&t, &d), None);
        assert_eq!(d.facts.room(&t).unwrap(), "1.2 TB free");
    }

    #[test]
    fn what_a_disk_does_not_say_is_not_shown() {
        let t = texts();
        let d = disk(json!({"health": null}));
        assert!(table(&t, &d).is_empty());
        assert_eq!(note(&t, &d), Some(t.t("dh.none")));
        assert_eq!(d.facts.room(&t), None);
        let d = disk(json!({"health": "wear", "asleep": true, "damaged": 12}));
        assert_eq!(table(&t, &d).len(), 1);
        assert_eq!(note(&t, &d), Some(t.t("dh.asleep")));
        // An older alpd or a strange word: no connection row.
        assert!(table(&t, &disk(json!({"link": {"kind": "virtio"}}))).is_empty());
    }

    #[test]
    fn a_fast_disk_on_a_slow_socket_says_so() {
        let t = texts();
        let row = |k: &str, m: Value| {
            table(&t, &disk(json!({"link": {"kind": k, "mbps": m}})))
                .remove(0)
                .1
        };
        assert_eq!(row("sata", json!(6000)), "SATA, 6 Gbit/s");
        assert_eq!(row("sata", json!(1500)), "SATA, 1.5 Gbit/s");
        assert_eq!(row("nvme", Value::Null), "NVMe");
        // The disk or the socket: named only when the disk says which.
        let usb = |mbps: u64, usb2: Value| {
            let l = json!({"link": {"kind": "usb", "mbps": mbps, "usb2_only": usb2}});
            table(&t, &disk(l)).remove(0).1
        };
        let why = |k: &str| format!("USB, 480 Mbit/s. {}", t.t(k));
        assert_eq!(usb(480, Value::Null), why("dh.slow"));
        assert_eq!(usb(480, json!(true)), why("dh.slow.disk"));
        assert_eq!(usb(480, json!(false)), why("dh.slow.socket"));
        // Slower than USB 2: not the disk's fault for sure.
        assert!(usb(12, json!(true)).ends_with(&t.t("dh.slow")));
        assert_eq!(usb(5000, json!(false)), "USB, 5 Gbit/s");
    }

    #[test]
    fn every_kind_of_disk_has_its_own_drawing() {
        let i = |kind: &str, link: &str, ssd: bool, stick: bool| {
            icon(&disk(
                json!({"kind": kind, "link": {"kind": link}, "ssd": ssd, "stick": stick}),
            ))
        };
        assert_eq!(i("internal", "nvme", true, false), "alp:ssd");
        assert_eq!(i("internal", "sata", false, false), "alp:hdd");
        assert_eq!(i("stick", "nvme", true, false), "alp:ssd");
        assert_eq!(i("stick", "usb", false, true), "alp:usb");
        assert_eq!(i("external", "usb", false, true), "alp:usb");
        assert_eq!(i("external", "usb", true, false), "alp:extssd");
        assert_eq!(i("external", "usb", false, false), "alp:exthdd");
    }

    #[test]
    fn the_systems_disk_inside_the_computer_is_no_stick() {
        let k =
            |kind: &str, link: &str| kind_key(&disk(json!({"kind": kind, "link": {"kind": link}})));
        assert_eq!(k("stick", "nvme"), "disks.kind.internal");
        assert_eq!(k("stick", "usb"), "disks.kind.stick");
        assert_eq!(k("internal", "sata"), "disks.kind.internal");
        assert_eq!(k("external", "usb"), "disks.kind.external");
    }

    #[test]
    fn long_numbers_are_readable() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }
}
