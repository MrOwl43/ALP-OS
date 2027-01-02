// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which old ALP-Archive of several disks a disk is one of, for the line in
//! the warning before it is erased (ADR 0103). The decision is pure; only
//! [`count_disks`] reads, and it reads one block of each archive part.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use serde_json::{Value, json};

use super::blockdev::{Disk, POOL_LABEL, Partition, archive_parts, size_text};

/// An old archive that is, or may be, on more disks than this one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Share {
    /// How many disks the archive has; `None`: not known.
    pub disks: Option<u64>,
    /// The kernel names of its other disks that are connected.
    pub others: Vec<String>,
    /// False: an encrypted archive does not say which one it is before it
    /// is opened, so the others only may belong to it.
    pub sure: bool,
}

/// What the old archive on `d` shares with the other disks of `list`.
/// `None`: there is none, it is on this disk alone, or nothing is known.
pub fn share(list: &[&Disk], d: &Disk) -> Option<Share> {
    let others = || list.iter().filter(|o| o.name != d.name && !in_use(o));
    let mut maybe = Vec::new();
    for p in archive_parts(d) {
        if let Some(id) = own_id(p) {
            let same: Vec<String> = others()
                .filter(|o| archive_parts(o).any(|q| own_id(q) == Some(id)))
                .map(|o| o.name.clone())
                .collect();
            if p.archive_disks.is_some_and(|n| n > 1) || !same.is_empty() {
                return Some(Share {
                    disks: p.archive_disks.filter(|n| *n > 1),
                    others: same,
                    sure: true,
                });
            }
        } else {
            maybe.extend(
                others()
                    .filter(|o| archive_parts(o).any(|q| own_id(q).is_none()))
                    .map(|o| o.name.clone()),
            );
        }
    }
    maybe.sort();
    maybe.dedup();
    (!maybe.is_empty()).then_some(Share {
        disks: None,
        others: maybe,
        sure: false,
    })
}

/// [`share`] as the screen gets it (`alp-installer disks`,
/// `disks/format/estimate`); null when there is nothing to say.
pub fn share_json(list: &[&Disk], d: &Disk) -> Value {
    let Some(s) = share(list, d) else {
        return Value::Null;
    };
    let others: Vec<Value> = list
        .iter()
        .filter(|o| s.others.contains(&o.name))
        .map(|o| {
            let serial = serial_if_twin(list, o);
            json!({"name": o.name, "model": o.model, "size": size_text(o.size_bytes),
                "serial_end": serial})
        })
        .collect();
    json!({"disks": s.disks, "others": others, "sure": s.sure})
}

/// The end of a disk's serial number, when another disk has the same model
/// and size and a different number: nothing else tells the two apart.
pub fn serial_if_twin<'a>(list: &[&Disk], d: &'a Disk) -> &'a str {
    let size = size_text(d.size_bytes);
    let mut twins = list
        .iter()
        .filter(|x| x.name != d.name && x.model == d.model && size_text(x.size_bytes) == size)
        .peekable();
    match twins.peek().is_some() && twins.all(|x| x.serial_end != d.serial_end) {
        true => &d.serial_end,
        false => "",
    }
}

/// A disk of the archive that is open now is never half of an old one.
fn in_use(d: &Disk) -> bool {
    d.own_archive || d.mounted || d.partitions.iter().any(|p| p.mounted)
}

/// The number every disk of an unencrypted archive carries.
fn own_id(p: &Partition) -> Option<&str> {
    (p.fstype == "btrfs" && !p.fs_uuid.is_empty()).then_some(p.fs_uuid.as_str())
}

/// Asks every unencrypted archive part in `disks` how many disks its
/// archive has.
pub fn count_disks<'a>(disks: impl Iterator<Item = &'a mut Disk>) {
    for d in disks {
        for p in &mut d.partitions {
            if p.fstype == "btrfs" && p.fs_label == POOL_LABEL {
                p.archive_disks = disks_in(&Path::new("/dev").join(&p.name));
            }
        }
    }
}

/// Where Btrfs keeps its superblock, and in it its magic and `num_devices`
/// (<https://btrfs.readthedocs.io/en/latest/dev/On-disk-format.html>).
const SUPERBLOCK: u64 = 0x1_0000;
const MAGIC: (usize, &[u8]) = (0x40, b"_BHRfS_M");
const NUM_DEVICES: usize = 0x88;

fn disks_in(dev: &Path) -> Option<u64> {
    let mut f = fs::File::open(dev).ok()?;
    f.seek(SeekFrom::Start(SUPERBLOCK)).ok()?;
    let mut block = [0u8; 4096];
    f.read_exact(&mut block).ok()?;
    if !block.get(MAGIC.0..)?.starts_with(MAGIC.1) {
        return None;
    }
    let n = block.get(NUM_DEVICES..NUM_DEVICES + 8)?;
    Some(u64::from_le_bytes(n.try_into().ok()?)).filter(|n| *n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inspect::blockdev::parse_lsblk;

    fn disk(name: &str, fstype: &str, uuid: &str) -> Value {
        json!({"name": name, "type": "disk", "size": 1_000_000_000_000u64, "model": name,
            "tran": "sata", "pttype": "gpt", "children": [
            {"name": format!("{name}1"), "type": "part", "size": 900_000_000_000u64,
             "partlabel": "alp-data", "fstype": fstype, "label": "alp-pool",
             "uuid": uuid, "mountpoints": [null]}]})
    }

    /// What the warning for the first disk may say; `count`: what its
    /// superblock answers.
    fn first(disks: Vec<Value>, count: Option<u64>) -> Option<Share> {
        let list = json!({"blockdevices": disks}).to_string();
        let mut disks = parse_lsblk(&list, &[]).unwrap();
        disks[0].partitions[0].archive_disks = count;
        share(&disks.iter().collect::<Vec<_>>(), &disks[0])
    }

    fn sure(disks: Option<u64>, others: &[&str]) -> Option<Share> {
        Some(Share {
            disks,
            others: others.iter().map(|s| s.to_string()).collect(),
            sure: true,
        })
    }

    #[test]
    fn a_disk_of_an_archive_of_two_or_three_names_the_others() {
        // A mirror and "use all the space" carry the same number alike.
        let two = vec![disk("sda", "btrfs", "aa"), disk("sdb", "btrfs", "aa")];
        assert_eq!(first(two.clone(), Some(2)), sure(Some(2), &["sdb"]));
        // The count could not be read: the number alone is proof enough.
        assert_eq!(first(two, None), sure(None, &["sdb"]));
        let three = ["sda", "sdb", "sdc"].map(|n| disk(n, "btrfs", "aa"));
        assert_eq!(
            first(three.to_vec(), Some(3)),
            sure(Some(3), &["sdb", "sdc"])
        );
    }

    /// R06 note 9: a mirror is often two disks of one model and size.
    #[test]
    fn two_equal_disks_are_told_apart_by_their_serial_number() {
        let of = |model: &str, serials: [&str; 2]| {
            let mut two = [disk("sda", "btrfs", "aa"), disk("sdb", "btrfs", "aa")];
            for (d, s) in two.iter_mut().zip(serials) {
                d["model"] = json!("WD Elements");
                d["serial"] = json!(s);
            }
            two[1]["model"] = json!(model);
            let list = json!({"blockdevices": two}).to_string();
            let disks = parse_lsblk(&list, &[]).unwrap();
            let all: Vec<_> = disks.iter().collect();
            share_json(&all, all[0])["others"][0]["serial_end"].clone()
        };
        assert_eq!(of("WD Elements", ["WX-1111", "WX-22A9"]), "22A9");
        // Two models need none; one number in every case says nothing.
        assert_eq!(of("Seagate", ["WX-1111", "WX-22A9"]), "");
        assert_eq!(of("WD Elements", ["0123456789", "0123456789"]), "");
        assert_eq!(of("WD Elements", ["WX-1111", "00000000"]), "");
    }

    #[test]
    fn the_other_disk_may_be_away() {
        assert_eq!(
            first(vec![disk("sda", "btrfs", "aa")], Some(2)),
            sure(Some(2), &[])
        );
        assert_eq!(first(vec![disk("sda", "btrfs", "aa")], None), None);
    }

    #[test]
    fn another_archive_is_not_named() {
        let l = vec![disk("sda", "btrfs", "aa"), disk("sdb", "btrfs", "bb")];
        assert_eq!(first(l, Some(1)), None);
        let l = vec![disk("sda", "btrfs", "aa"), disk("sdb", "crypto_LUKS", "x")];
        assert_eq!(first(l, Some(1)), None);
    }

    #[test]
    fn a_locked_archive_only_says_that_it_may_be() {
        let one = disk("sda", "crypto_LUKS", "x");
        assert_eq!(first(vec![one.clone()], None), None);
        let l = vec![
            one,
            disk("sdb", "crypto_LUKS", "y"),
            disk("sdc", "btrfs", "a"),
        ];
        assert_eq!(
            first(l, None),
            Some(Share {
                disks: None,
                others: vec!["sdb".into()],
                sure: false
            })
        );
    }

    #[test]
    fn the_archive_in_use_is_not_an_old_one() {
        let mut open = disk("sdb", "crypto_LUKS", "y");
        open["children"][0]["mountpoints"] = json!(["/var/lib/alp"]);
        assert_eq!(
            first(vec![disk("sda", "crypto_LUKS", "x"), open], None),
            None
        );
    }

    #[test]
    fn the_superblock_says_how_many_disks_there_are() {
        let path = std::env::temp_dir().join(format!("alp-share-{}", std::process::id()));
        let mut bytes = vec![0u8; 0x1_0000 + 4096];
        fs::write(&path, &bytes).unwrap();
        assert_eq!(disks_in(&path), None, "no Btrfs there");
        bytes[0x1_0040..0x1_0048].copy_from_slice(b"_BHRfS_M");
        bytes[0x1_0088] = 2;
        fs::write(&path, &bytes).unwrap();
        assert_eq!(disks_in(&path), Some(2));
        fs::write(&path, &bytes[..0x1_0100]).unwrap();
        assert_eq!(disks_in(&path), None, "cut short");
        fs::remove_file(&path).unwrap();
    }
}
