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
    /// `usb`, `sata`, `nvme`; "" when not one of them.
    pub link: String,
    pub mbps: Option<u64>,
    /// Room left, while ALP-OS has the disk open.
    pub free: Option<u64>,
}

impl Facts {
    pub fn from_json(d: &Value) -> Self {
        Facts {
            hours: d["hours"].as_u64(),
            damaged: d["damaged"].as_u64(),
            asleep: d["asleep"] == true,
            link: match d["link"]["kind"].as_str() {
                Some(k @ ("usb" | "sata" | "nvme")) => k.to_string(),
                _ => String::new(),
            },
            mbps: d["link"]["mbps"].as_u64(),
            free: d["free_bytes"].as_u64(),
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
            // A new disk on an old socket: worth knowing, and easy to mend.
            Some(m) if self.link == "usb" => {
                format!("{kind}, {m} Mbit/s. {}", t.t("dh.slow"))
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
        assert!(row("usb", json!(480)).starts_with("USB, 480 Mbit/s. "));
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
