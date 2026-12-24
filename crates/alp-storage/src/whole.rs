// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which disks make up an old archive, before anything is changed. Every
//! member of the pool carries the archive's own id, how many disks it was
//! made of and which of them it is (the Btrfs superblock). An encrypted
//! member shows that only once it is open, so it is opened read-only for
//! the moment of reading; nothing is mounted and nothing is written.

use alp_hw::{HwError, Result};
use zeroize::Zeroizing;

use crate::pool::{CODE_OPEN, PASSWORD_SLOTS, RECOVERY_SLOTS, Run, keyslots};
use crate::restart_unlock::{NO_TOKENS, WRONG_KEY};

/// A member's name while it is looked into (`/dev/mapper/<this>`).
const LOOK: &str = "alp-pool-look";

/// What one member says about its archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub archive: String,
    /// How many disks the archive has.
    pub of: usize,
    /// Which of them this one is.
    pub number: u64,
    /// The disk's own id: two with the same one are copies of each other.
    pub id: String,
    /// Goes up with every change of the archive.
    pub age: u64,
    /// The ids of the disks that hold its chunk tree (a mirror of two: both).
    pub named: Vec<String>,
}

/// The secret an encrypted member is opened with.
#[derive(Clone, Copy)]
pub enum Secret<'a> {
    Words(&'a str),
    Password(&'a str),
}

/// Two disks say that they are the same one of an archive: one is a copy
/// of the other, and which of them is the newer cannot be told.
pub const COPIES: &str = "one of the disks is a copy of another one";

fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

fn error(detail: String) -> HwError {
    HwError {
        code: CODE_OPEN,
        detail,
    }
}

/// `btrfs inspect-internal dump-super -f`.
fn parse(text: &str) -> Option<Member> {
    let value = |k: &str| {
        text.lines().find_map(|l| {
            let mut w = l.split_whitespace();
            (w.next() == Some(k)).then(|| w.next()).flatten()
        })
    };
    let m = Member {
        archive: value("fsid")?.to_ascii_lowercase(),
        of: value("num_devices")?.parse().ok()?,
        number: value("dev_item.devid")?.parse().ok()?,
        id: value("dev_item.uuid")?.to_ascii_lowercase(),
        age: value("generation")?.parse().ok()?,
        named: named(text),
    };
    (m.of > 0).then_some(m)
}

/// `dev_uuid`s of the superblock's list of system chunks.
fn named(text: &str) -> Vec<String> {
    let mut ids: Vec<String> = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("dev_uuid"))
        .map(|u| u.trim().to_ascii_lowercase())
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// Read a member without encryption, or an opened one.
pub fn member(r: &mut dyn Run, dev: &str) -> Result<Member> {
    let out = r.run(
        "btrfs",
        &owned(&["inspect-internal", "dump-super", "-f", dev]),
        None,
    );
    if !out.ok {
        return Err(error(format!("read {dev}: {}", out.stderr.trim())));
    }
    parse(&out.stdout).ok_or_else(|| error(format!("{dev} does not say which archive it is of")))
}

/// Does the disk `first` say of the archive less than `new` does: did it miss
/// something? An error: not known, or `new` is not of the same archive.
pub(crate) fn is_older(r: &mut dyn Run, first: &str, new: &str) -> Result<bool> {
    let (a, b) = (member(r, first)?, member(r, new)?);
    if a.archive != b.archive {
        return Err(error(format!("{new} is not of this archive")));
    }
    Ok(a.age < b.age)
}

/// Read an encrypted member; `None`: `secret` does not open it.
pub fn member_inside(r: &mut dyn Run, dev: &str, secret: Secret) -> Result<Option<Member>> {
    let (text, slots) = match secret {
        Secret::Words(s) => (s, RECOVERY_SLOTS),
        Secret::Password(s) => (s, PASSWORD_SLOTS),
    };
    if text.is_empty() || text.contains('\n') {
        return Ok(None);
    }
    let mapped = format!("/dev/mapper/{LOOK}");
    // Left by an alpd that was stopped in the middle.
    if r.run("test", &owned(&["-e", &mapped]), None).ok {
        close(r)?;
    }
    let mut input = Zeroizing::new(Vec::with_capacity(text.len() + 1));
    input.extend_from_slice(text.as_bytes());
    input.push(b'\n');
    let used = keyslots(r, dev)?;
    for slot in slots.into_iter().filter(|s| used.contains(s)) {
        let out = r.run(
            "cryptsetup",
            &owned(&[
                "open",
                "--type",
                "luks2",
                "--readonly",
                NO_TOKENS,
                &format!("--key-slot={slot}"),
                dev,
                LOOK,
            ]),
            Some(&input),
        );
        if out.ok {
            let read = member(r, &mapped);
            // The kernel must not remember the archive under this name.
            r.run(
                "btrfs",
                &owned(&["device", "scan", "--forget", &mapped]),
                None,
            );
            close(r)?;
            return read.map(Some);
        }
        if out.code != Some(WRONG_KEY) && !out.stderr.contains("No key available") {
            return Err(error(format!("open {dev}: {}", out.stderr.trim())));
        }
    }
    Ok(None)
}

fn close(r: &mut dyn Run) -> Result<()> {
    let out = r.run("cryptsetup", &owned(&["close", LOOK]), None);
    if out.ok {
        Ok(())
    } else {
        Err(error(format!("close {LOOK}: {}", out.stderr.trim())))
    }
}

/// Of `found` (a name and what it says), the ones of `archive`, and how
/// many of its disks are not there. A disk that left the archive (ADR 0058)
/// still says that it is one of two: what the newest one says counts. A disk
/// that was replaced (ADR 0068) has a number of its own, so a mirror also
/// says by their ids which two it is made of.
pub fn of_archive(
    archive: &str,
    found: &[(String, Member)],
) -> std::result::Result<(Vec<String>, usize), &'static str> {
    let mut ours: Vec<_> = found.iter().filter(|(_, m)| m.archive == archive).collect();
    ours.sort_by_key(|(_, m)| std::cmp::Reverse(m.age));
    let of = ours.first().map_or(0, |(_, m)| m.of);
    // Not while a disk joins or leaves, nor in an archive on more disks.
    if let Some(named) = ours.first().map(|(_, m)| m.named.clone())
        && named.len() == of
        && of > 1
    {
        ours.retain(|(_, m)| named.contains(&m.id));
    }
    let mut kept: Vec<&(String, Member)> = Vec::new();
    for o in ours.into_iter().filter(|(_, m)| m.of == of) {
        match kept.iter().find(|k| k.1.number == o.1.number) {
            Some(k) if k.1.id == o.1.id => return Err(COPIES),
            // It left, and another disk took its place.
            Some(_) => {}
            None => kept.push(o),
        }
    }
    // As they were found: the disk that was asked about comes first.
    let names = found
        .iter()
        .filter(|f| kept.iter().any(|k| std::ptr::eq(*k, *f)))
        .map(|(n, _)| n.clone())
        .collect();
    Ok((names, of.saturating_sub(kept.len())))
}

/// How many disks are missing beside `members`? `None`: they are not
/// different disks of one archive.
pub fn missing(members: &[Member]) -> Option<usize> {
    let first = members.first()?;
    let named: Vec<(String, Member)> = members.iter().map(|m| ("".into(), m.clone())).collect();
    let (ours, missing) = of_archive(&first.archive, &named).ok()?;
    (ours.len() == members.len() && members.iter().all(|m| m.of == ours.len() + missing))
        .then_some(missing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pool::Out;

    fn m(archive: &str, of: usize, number: u64) -> Member {
        Member {
            archive: archive.into(),
            of,
            number,
            id: format!("{archive}{number}"),
            age: 9,
            named: Vec::new(),
        }
    }

    const SUPER: &str = "superblock: bytenr=65536, device=/dev/x\n\
        csum_type\t\t0 (crc32c)\nmagic\t\t\t_BHRfS_M [match]\n\
        fsid\t\t\tBEA1778A-89af-4ded-9bef-cd865dd25662\nmetadata_uuid\t\t00000000\n\
        generation\t\t9\nchunk_root_generation\t7\nnum_devices\t\t2\ndev_item.uuid\t\tBEA1778A-89af-4ded-9bef-cd865dd256622\n\
        dev_item.fsid\t\t22 [match]\ndev_item.devid\t\t2\n";

    #[test]
    fn a_member_says_its_archive_and_its_place() {
        let want = m("bea1778a-89af-4ded-9bef-cd865dd25662", 2, 2);
        assert_eq!(parse(SUPER), Some(want));
        assert_eq!(
            parse(&SUPER.replace("num_devices\t\t2", "num_devices\t\t0")),
            None
        );
        assert_eq!(parse("ERROR: bad magic"), None);
    }

    #[test]
    fn only_all_disks_of_one_archive_are_a_whole_one() {
        let one_whole = |m: &[Member]| missing(m) == Some(0);
        assert!(one_whole(&[m("a", 1, 1)]));
        assert!(one_whole(&[m("a", 2, 2), m("a", 2, 1)]));
        assert!(!one_whole(&[]));
        // One of two; of two archives; a copy; one that was left out later.
        assert!(!one_whole(&[m("a", 2, 1)]));
        assert!(!one_whole(&[m("a", 2, 1), m("b", 2, 2)]));
        assert!(!one_whole(&[m("a", 1, 1), m("b", 1, 1)]));
        assert!(!one_whole(&[m("a", 2, 1), m("a", 2, 1)]));
        assert!(!one_whole(&[m("a", 1, 1), m("a", 2, 2)]));
        // What is left of a pair, and of three.
        assert_eq!(missing(&[m("a", 2, 2)]), Some(1));
        assert_eq!(missing(&[m("a", 3, 1), m("a", 3, 3)]), Some(1));
        assert_eq!(missing(&[m("a", 2, 1), m("b", 2, 2)]), None);
    }

    #[test]
    fn the_other_disk_is_found_among_other_archives() {
        let f = [
            ("sdb".to_string(), m("a", 2, 1)),
            ("sdc".to_string(), m("b", 1, 1)),
            ("sdd".to_string(), m("a", 2, 2)),
        ];
        assert_eq!(
            of_archive("a", &f),
            Ok((vec!["sdb".into(), "sdd".into()], 0))
        );
        assert_eq!(of_archive("a", &f[..2]), Ok((vec!["sdb".into()], 1)));
        let copy = [f[0].clone(), ("sde".into(), m("a", 2, 1))];
        assert_eq!(of_archive("a", &copy), Err(COPIES));
    }

    /// ADR 0058: a disk was added, and the archive went back to one disk.
    /// The one that left still says that it is the second of two.
    #[test]
    fn a_disk_that_left_the_archive_is_no_part_of_it() {
        let old = |mut m: Member, id: &str| {
            m.age = 5;
            m.id = id.into();
            m
        };
        let left = ("sdb".to_string(), old(m("a", 2, 2), "left"));
        let first = ("sda".to_string(), m("a", 1, 1));
        let whole = Ok((vec!["sda".to_string()], 0));
        assert_eq!(of_archive("a", &[first.clone(), left.clone()]), whole);
        assert_eq!(of_archive("a", &[left.clone(), first.clone()]), whole);
        assert_eq!(missing(&[first.1, left.1.clone()]), None);
        // By itself it says so: one is missing beside it.
        assert_eq!(missing(std::slice::from_ref(&left.1)), Some(1));
        // Another disk took its place.
        let pair = [
            left.clone(),
            ("sda".into(), m("a", 2, 1)),
            ("sdc".into(), m("a", 2, 2)),
        ];
        assert_eq!(
            of_archive("a", &pair),
            Ok((vec!["sda".into(), "sdc".into()], 0))
        );
    }

    /// ADR 0068: disk 2 was replaced by disk 3. Counted by numbers alone, the
    /// old one would be a third of two, or the second one while 3 is away.
    #[test]
    fn a_replaced_disk_is_no_part_of_the_archive() {
        let of = |n: u64| {
            let mut m = m("a", 2, n);
            m.named = vec!["a1".into(), "a3".into()];
            (format!("sd{n}"), m)
        };
        let mut old = of(2);
        old.1.age = 5;
        old.1.named = vec!["a1".into(), "a2".into()];
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let all = [old.clone(), of(1), of(3)];
        assert_eq!(of_archive("a", &all), Ok((names(&["sd1", "sd3"]), 0)));
        assert_eq!(of_archive("a", &all[..2]), Ok((names(&["sd1"]), 1)));
        assert_eq!(missing(&[of(1).1, old.1.clone()]), None);
        assert_eq!(missing(&[of(1).1, of(3).1]), Some(0));
        // By itself it still opens to look, if everything else is lost.
        assert_eq!(missing(&[old.1]), Some(1));
        // Half way, three are counted and the list names two: no guess.
        let mut half = [of(1), of(2), of(3)];
        half.iter_mut().for_each(|(_, m)| m.of = 3);
        assert_eq!(of_archive("a", &half).unwrap().1, 0);
        let text = "\t\t\tstripe 0 devid 1 offset 9\n\t\t\tdev_uuid AB-1\n\
                    \t\t\tstripe 1 devid 3 offset 9\n\t\t\tdev_uuid cd-2\n";
        let m = parse(&format!("{SUPER}{text}")).unwrap();
        assert_eq!(m.named, ["ab-1", "cd-2"]);
    }

    /// Slot 3 opens with "right".
    #[derive(Default)]
    struct Fake {
        open: bool,
        seen: Vec<String>,
        unreadable: bool,
    }

    impl Run for Fake {
        fn run(&mut self, program: &str, args: &[String], stdin: Option<&[u8]>) -> Out {
            self.seen.push(format!("{program} {}", args.join(" ")));
            let (ok, stdout, stderr) = match (program, args[0].as_str()) {
                ("test", _) => (self.open, "", ""),
                ("cryptsetup", "luksDump") => {
                    (true, "Keyslots:\n  0: luks2\n  3: luks2\nTokens:\n", "")
                }
                ("cryptsetup", "open") => {
                    assert!(args.iter().any(|a| a == "--readonly"));
                    let ok = stdin == Some(b"right\n");
                    self.open |= ok;
                    (ok, "", "No key available with this passphrase.")
                }
                ("cryptsetup", _) => {
                    self.open = false;
                    (true, "", "")
                }
                ("btrfs", "inspect-internal") => (!self.unreadable, SUPER, "I/O error"),
                _ => (true, "", ""),
            };
            Out {
                ok,
                code: None,
                stdout: stdout.into(),
                stderr: stderr.into(),
            }
        }
    }

    #[test]
    fn an_encrypted_member_is_closed_again_whatever_happens() {
        let mut r = Fake::default();
        let got = member_inside(&mut r, "/dev/sdb1", Secret::Password("right")).unwrap();
        assert_eq!(got.unwrap().number, 2);
        assert!(!r.open);
        assert!(
            r.seen
                .iter()
                .all(|s| !s.contains("right") && !s.starts_with("mount"))
        );
        r.unreadable = true;
        assert!(member_inside(&mut r, "/dev/sdb1", Secret::Password("right")).is_err());
        assert!(!r.open);
        for wrong in ["", "wrong", "right\nx"] {
            let got = member_inside(&mut r, "/dev/sdb1", Secret::Password(wrong)).unwrap();
            assert_eq!(got, None);
        }
        // The words have no slot on this one: nothing is tried.
        r.seen.clear();
        assert_eq!(
            member_inside(&mut r, "/dev/sdb1", Secret::Words("right")).unwrap(),
            None
        );
        assert!(!r.seen.iter().any(|s| s.contains(" open ")));
        // One left open by an earlier look goes first.
        r.open = true;
        r.unreadable = false;
        assert!(member_inside(&mut r, "/dev/sdb1", Secret::Password("right")).is_ok());
        assert!(!r.open);
    }
}
