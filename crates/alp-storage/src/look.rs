// SPDX-License-Identifier: AGPL-3.0-or-later
//! An old archive with a disk lost for good, opened on a new system only
//! to look and to copy out (ADR 0041). Each disk of a safe pair holds every
//! file, so nothing is written to the one that is left:
//!
//! - the kernel is told that the partition is read-only, and an encrypted
//!   one is opened read-only, so the file system cannot be made writable;
//! - no key slot is added: the disk's own volume key is kept in this
//!   system's encrypted index instead;
//! - Btrfs plays back no log (`rescue=nologreplay`), which a read-only
//!   mount would otherwise write to the disk.

use std::path::{Path, PathBuf};

use alp_hw::{HwError, Result};
use zeroize::Zeroizing;

use crate::pool::{CODE_OPEN, LABEL, MAPPER_PREFIX, PASSWORD_SLOTS, RECOVERY_SLOTS, Run, keyslots};
use crate::restart_unlock::{NO_TOKENS, WRONG_KEY};
use crate::whole::Secret;

/// How it is mounted.
pub const OPTIONS: &str = "noatime,degraded,ro,rescue=nologreplay";

/// A disk that is left: its partition and, when it is encrypted, the file
/// with its volume key ([`keep_key`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Left {
    pub dev: String,
    pub key: Option<PathBuf>,
}

fn run(r: &mut dyn Run, program: &str, args: &[&str]) -> Result<String> {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let out = r.run(program, &args, None);
    if out.ok {
        Ok(out.stdout)
    } else {
        Err(error(format!("{program}: {}", out.stderr.trim())))
    }
}

fn error(detail: String) -> HwError {
    HwError {
        code: CODE_OPEN,
        detail,
    }
}

/// Writes the volume key of the encrypted `dev` to `to`, a new file that
/// only root reads. `Ok(false)`: `secret` does not open it. The disk is
/// only read.
pub fn keep_key(r: &mut dyn Run, dev: &str, secret: Secret, to: &Path) -> Result<bool> {
    let (text, slots) = match secret {
        Secret::Words(s) => (s, RECOVERY_SLOTS),
        Secret::Password(s) => (s, PASSWORD_SLOTS),
    };
    if text.is_empty() || text.contains('\n') {
        return Ok(false);
    }
    let mut input = Zeroizing::new(Vec::with_capacity(text.len() + 1));
    input.extend_from_slice(text.as_bytes());
    input.push(b'\n');
    let used = keyslots(r, dev)?;
    for slot in slots.into_iter().filter(|s| used.contains(s)) {
        let args = [
            "luksDump",
            "--batch-mode",
            "--dump-volume-key",
            "--volume-key-file",
            &to.to_string_lossy(),
            NO_TOKENS,
            &format!("--key-slot={slot}"),
            dev,
        ]
        .map(str::to_string);
        let out = r.run("cryptsetup", &args, Some(&input));
        if out.ok {
            return Ok(true);
        }
        if out.code != Some(WRONG_KEY) && !out.stderr.contains("No key available") {
            return Err(error(format!("read {dev}: {}", out.stderr.trim())));
        }
    }
    Ok(false)
}

/// Mounts what is left at `mnt`. Nothing is written to a disk.
pub fn open(left: &[Left], mnt: &str, r: &mut dyn Run) -> Result<()> {
    if run(r, "mountpoint", &["-q", mnt]).is_ok() {
        return Ok(());
    }
    let mut maps = Vec::with_capacity(left.len());
    for (i, l) in left.iter().enumerate() {
        run(r, "blockdev", &["--setro", &l.dev])?;
        let Some(key) = &l.key else {
            for (tag, want) in [("TYPE", "btrfs"), ("LABEL", LABEL)] {
                let is = run(r, "blkid", &["-p", "-o", "value", "-s", tag, &l.dev])?;
                if is.trim() != want {
                    return Err(error(format!("{} is not an ALP-OS pool member", l.dev)));
                }
            }
            maps.push(l.dev.clone());
            continue;
        };
        let name = format!("{MAPPER_PREFIX}{i}");
        let map = format!("/dev/mapper/{name}");
        if run(r, "test", &["-e", &map]).is_err() {
            run(
                r,
                "cryptsetup",
                &[
                    "open",
                    "--type",
                    "luks2",
                    "--readonly",
                    NO_TOKENS,
                    "--volume-key-file",
                    &key.to_string_lossy(),
                    &l.dev,
                    &name,
                ],
            )?;
        }
        // Whoever opened it: never one that can be written to.
        if run(r, "blockdev", &["--getro", &map])?.trim() != "1" {
            return Err(error(format!("{map} is open for writing")));
        }
        maps.push(map);
    }
    let first = maps.first().ok_or_else(|| error("no disk".into()))?.clone();
    run(r, "btrfs", &["device", "scan"])?;
    run(r, "mkdir", &["-p", mnt])?;
    run(r, "mount", &["-t", "btrfs", "-o", OPTIONS, &first, mnt])?;
    Ok(())
}

/// The partitions may be written to again (after [`crate::pool::close`]).
pub fn release(left: &[Left], r: &mut dyn Run) {
    for l in left {
        let _ = run(r, "blockdev", &["--setrw", &l.dev]);
    }
}

/// Does the archive that is open at `mnt` hold everything without its `lost`
/// disks? One of them may have been joining (ADR 0058): not every file is
/// on both then, but the first disk has them all.
pub fn all_here(mnt: &str, lost: usize, r: &mut dyn Run) -> Result<bool> {
    let df = run(r, "btrfs", &["filesystem", "df", mnt])?;
    if holds_all(&df, lost) {
        return Ok(true);
    }
    let usage = run(r, "btrfs", &["device", "usage", "--raw", mnt])?;
    Ok(lost == 1 && missing_only_doubles(&usage))
}

/// `btrfs device usage`: is everything on the missing disk also on another?
fn missing_only_doubles(usage: &str) -> bool {
    let mut away = 0;
    let mut here = true;
    let mut doubles = true;
    for l in usage.lines() {
        if l.contains(", ID: ") {
            here = l.starts_with('/');
            away += usize::from(!here);
            continue;
        }
        let Some((kind, _)) = l.trim().split_once(':') else {
            continue;
        };
        if let Some((_, way)) = kind.split_once(',')
            && !here
        {
            doubles &= way == "RAID1";
        }
    }
    away == 1 && doubles
}

/// Does what is left hold everything? `df`: `btrfs filesystem df`.
fn holds_all(df: &str, lost: usize) -> bool {
    let mut data = false;
    for l in df.lines() {
        let Some((what, rest)) = l.trim().split_once(", ") else {
            continue;
        };
        if !["Data", "System", "Metadata", "Data+Metadata"].contains(&what) {
            continue;
        }
        data |= what.starts_with("Data");
        if rest.ends_with("used=0.00B") {
            continue;
        }
        let copies = match rest.split(':').next().unwrap_or("") {
            "RAID1" | "RAID10" => 2,
            "RAID1C3" => 3,
            "RAID1C4" => 4,
            _ => 1,
        };
        if copies <= lost {
            return false;
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pool::{Out, System};
    use std::fs;
    use std::process::Command;

    #[derive(Default)]
    struct Fake {
        seen: Vec<String>,
        writable: bool,
    }
    impl Run for Fake {
        fn run(&mut self, program: &str, args: &[String], _: Option<&[u8]>) -> Out {
            let line = format!("{program} {}", args.join(" "));
            let (ok, stdout) = match program {
                "mountpoint" | "test" => (false, ""),
                "blkid" if line.contains("TYPE") => (true, "btrfs\n"),
                "blkid" => (true, "alp-pool\n"),
                "blockdev" if line.contains("getro") => {
                    (true, if self.writable { "0\n" } else { "1\n" })
                }
                _ => (true, ""),
            };
            self.seen.push(line);
            Out {
                ok,
                code: None,
                stdout: stdout.into(),
                stderr: String::new(),
            }
        }
    }

    #[test]
    fn an_encrypted_disk_is_opened_read_only_with_the_kept_key() {
        let left = [Left {
            dev: "/dev/sdb1".into(),
            key: Some("/index/k".into()),
        }];
        let mut r = Fake::default();
        open(&left, "/m", &mut r).unwrap();
        let want = [
            "blockdev --setro /dev/sdb1",
            "cryptsetup open --type luks2 --readonly --disable-external-tokens --volume-key-file /index/k /dev/sdb1 alp-pool-0",
            "blockdev --getro /dev/mapper/alp-pool-0",
            "btrfs device scan",
            "mkdir -p /m",
            "mount -t btrfs -o noatime,degraded,ro,rescue=nologreplay /dev/mapper/alp-pool-0 /m",
        ];
        r.seen
            .retain(|s| !s.starts_with("test") && !s.starts_with("mountpoint"));
        assert_eq!(r.seen, want);
        let mut r = Fake {
            writable: true,
            ..Fake::default()
        };
        assert!(open(&left, "/m", &mut r).is_err());
        assert!(!r.seen.iter().any(|s| s.starts_with("mount ")));
    }

    #[test]
    fn only_a_pair_holds_every_file() {
        let df = |data: &str| {
            format!(
                "Data, {data}: total=1.00GiB, used=0.50GiB\nSystem, RAID1: total=8.00MiB, used=16.00KiB\nMetadata, RAID1: total=1.00GiB, used=1.00MiB\nGlobalReserve, single: total=3.25MiB, used=0.00B\n"
            )
        };
        assert!(holds_all(&df("RAID1"), 1));
        assert!(!holds_all(&df("RAID1"), 2));
        assert!(!holds_all(&df("RAID1C3"), 2));
        assert!(holds_all(&df("RAID1C3").replace("RAID1:", "RAID1C3:"), 2));
        assert!(!holds_all(&df("single"), 1));
        assert!(holds_all(
            &(df("RAID1") + "Data, single: total=1.00GiB, used=0.00B\n"),
            1
        ));
        assert!(!holds_all("", 1));
    }

    fn sh(script: &str) -> bool {
        Command::new("sh")
            .args(["-ec", script])
            .output()
            .is_ok_and(|o| o.status.success())
    }

    /// A real pair in image files, cut off as by a power cut, with the log
    /// that a mount would play back. Needs root and loop devices.
    #[test]
    fn not_one_byte_of_the_disk_that_is_left_changes() {
        let d = std::env::temp_dir().join(format!("alp-look-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("m")).unwrap();
        let at = d.to_string_lossy().into_owned();
        let made = sh(&format!(
            "cd {at}; truncate -s 300M a b; A=$(losetup -f --show a); B=$(losetup -f --show b); \
             trap 'umount m || true; losetup -d $A $B' EXIT; \
             mkfs.btrfs -q -L {LABEL} -d raid1 -m raid1 $A $B; mount -t btrfs -o commit=300 $A m; \
             mkdir m/x; dd if=/dev/urandom of=m/x/1 bs=1M count=20; sync; umount m; \
             mount -t btrfs -o commit=300 $A m; \
             for i in 1 2 3; do echo more >> m/x/1; sync m/x/1; done; \
             cp a left; cp a before; losetup -f --show left > dev"
        ));
        if !made {
            eprintln!("skipped: no root, loop devices or Btrfs here");
            let _ = fs::remove_dir_all(&d);
            return;
        }
        let dev = fs::read_to_string(d.join("dev"))
            .unwrap()
            .trim()
            .to_string();
        // Without a log to play back this test would prove nothing.
        assert!(!sh(&format!(
            "btrfs inspect-internal dump-super {dev} | grep -q '^log_root[[:space:]]*0$'"
        )));
        let left = [Left {
            dev: dev.clone(),
            key: None,
        }];
        let mnt = d.join("m").to_string_lossy().into_owned();
        let opened = open(&left, &mnt, &mut System);
        let df = run(&mut System, "btrfs", &["filesystem", "df", &mnt]).unwrap_or_default();
        let read = sh(&format!(
            "cd {at}; test $(stat -c %s m/x/1) -ge 20971520; cat m/x/1 >/dev/null"
        ));
        let kept = !sh(&format!("cd {at}; touch m/x/2"))
            && !sh(&format!("cd {at}; mount -o remount,rw m && touch m/x/2"));
        let closed = sh(&format!("umount {mnt}"));
        release(&left, &mut System);
        sh(&format!("losetup -d {dev}; sync"));
        let same = sh(&format!("cd {at}; cmp left before"));
        let _ = fs::remove_dir_all(&d);
        opened.unwrap();
        assert!(
            read && kept && closed && same,
            "{read} {kept} {closed} {same}"
        );
        assert!(holds_all(&df, 1) && !holds_all(&df, 2), "{df}");
    }

    /// ADR 0058: a second disk was joining when the computer broke, and one
    /// of the two is lost as well. Needs root and loop devices.
    #[test]
    fn half_way_to_a_second_disk_only_the_first_one_has_everything() {
        let d = std::env::temp_dir().join(format!("alp-look-half-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("m")).unwrap();
        let at = d.to_string_lossy().into_owned();
        let made = sh(&format!(
            "cd {at}; truncate -s 1G a b; A=$(losetup -f --show a); B=$(losetup -f --show b); \
             trap 'umount m || true; losetup -d $A $B' EXIT; \
             mkfs.btrfs -q -L {LABEL} -d single -m dup $A; mount -t btrfs $A m; \
             for i in 1 2 3 4; do dd if=/dev/urandom of=m/$i bs=1M count=80; done; sync; \
             btrfs device add -f $B m; btrfs balance start -f -mconvert=raid1 -dconvert=raid1,limit=1 m"
        ));
        if !made {
            eprintln!("skipped: no root, loop devices or Btrfs here");
            let _ = fs::remove_dir_all(&d);
            return;
        }
        let mnt = d.join("m").to_string_lossy().into_owned();
        let mut said = Vec::new();
        for (disk, all) in [("a", true), ("b", false)] {
            assert!(sh(&format!("cd {at}; losetup -f --show {disk} > dev")));
            let dev = fs::read_to_string(d.join("dev"))
                .unwrap()
                .trim()
                .to_string();
            let left = [Left {
                dev: dev.clone(),
                key: None,
            }];
            let r = &mut System;
            // The kernel may refuse the second one: that is no archive either.
            let here = open(&left, &mnt, r).and_then(|()| all_here(&mnt, 1, r));
            let df = run(r, "btrfs", &["filesystem", "df", &mnt]).unwrap_or_default();
            let read = sh(&format!("cd {at}; cat m/1 m/2 m/3 m/4 >/dev/null"));
            sh(&format!("umount {mnt}"));
            release(&left, r);
            sh(&format!("losetup -d {dev}; sync"));
            said.push((here.unwrap_or(false), all, read, df));
        }
        let _ = fs::remove_dir_all(&d);
        for (here, all, read, df) in said {
            assert_eq!(here, all, "{df}");
            assert!(read || !all, "{df}");
            assert!(!all || !holds_all(&df, 1), "nothing was half way: {df}");
        }
    }

    #[test]
    fn what_the_missing_disk_holds_is_read_from_the_usage() {
        let usage = |away: &str| {
            format!(
                "/dev/loop0, ID: 1\n   Device size: 9\n   Data,single: 8\n   Data,RAID1: 8\n\n\
                 <missing disk>, ID: 2\n   Device size: 0\n   Device slack: 0\n   {away}\n   Unallocated: 7\n"
            )
        };
        assert!(missing_only_doubles(&usage("Data,RAID1: 8")));
        assert!(!missing_only_doubles(&usage("Data,single: 8")));
        assert!(!missing_only_doubles(&usage("Data,RAID0: 8")));
        assert!(!missing_only_doubles(
            "/dev/loop0, ID: 1\n   Data,single: 8\n"
        ));
        assert!(!missing_only_doubles(""));
    }

    #[test]
    fn the_key_is_read_and_the_header_stays() {
        let d = std::env::temp_dir().join(format!("alp-look-key-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let at = d.to_string_lossy().into_owned();
        let slot = "--pbkdf pbkdf2 --pbkdf-force-iterations 1000";
        if !sh(&format!(
            "cd {at}; truncate -s 20M l; printf k > k; cryptsetup luksFormat -q --type luks2 {slot} l k; \
             printf 'right\\n' | cryptsetup luksAddKey -q --key-file k {slot} --new-key-slot 3 l; cp l before"
        )) {
            eprintln!("skipped: no cryptsetup here");
            let _ = fs::remove_dir_all(&d);
            return;
        }
        let (dev, to) = (d.join("l").to_string_lossy().into_owned(), d.join("vk"));
        let r = &mut System;
        assert!(!keep_key(r, &dev, Secret::Password("wrong"), &to).unwrap());
        assert!(!keep_key(r, &dev, Secret::Words("right"), &to).unwrap());
        assert!(!to.exists());
        assert!(keep_key(r, &dev, Secret::Password("right"), &to).unwrap());
        assert!(sh(&format!(
            "cd {at}; cmp l before; test $(stat -c %a vk) = 400; cryptsetup open --test-passphrase --volume-key-file vk l x"
        )));
        let _ = fs::remove_dir_all(&d);
    }
}
