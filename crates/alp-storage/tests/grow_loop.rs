// SPDX-License-Identifier: AGPL-3.0-or-later
//! Adding a disk and going back (ADR 0058), and replacing a broken one (ADR
//! 0068), on a real btrfs, with files as pretend disks. Not part of the normal test run: it needs root and a
//! kernel with btrfs and loop devices.
//!
//!     ALP_LOOP_TEST=1 cargo test -p alp-storage --test grow_loop -- --ignored --test-threads=1
//!
//! It can never reach a real disk: [`Guard`] looks at every command before it
//! runs and stops the test when one names a device that is not a loop device
//! backed by a file this test made ([`Lab::own`]). Everything is detached and
//! deleted at the end, also after a failure. The encrypted test also needs
//! dm-crypt, and a computer without an ALP-Archive of its own.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use alp_hw::{DiskId, PoolMember, PoolPlan, Protection, RaidProfile};
use alp_storage::grow::{self, Balance, Facts, Step, Way};
use alp_storage::pool::{self, Opened, Out, Run, System};
use alp_storage::scrub::{self, Phase};

const GIB: u64 = 1 << 30;

fn sh(cmd: &str, args: &[&str]) -> String {
    let o = Command::new(cmd).args(args).output().unwrap();
    assert!(
        o.status.success(),
        "{cmd} {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// The pretend disks: files in one folder of its own, and what is mounted.
struct Lab {
    dir: PathBuf,
    /// An outer btrfs, so that both files can be frozen at one moment.
    outer: PathBuf,
    mnt: String,
    /// The mappings `alp-pool-…` are ours: none was there before.
    crypt: bool,
}

fn mapping(i: usize) -> String {
    format!("/dev/mapper/{}{i}", pool::MAPPER_PREFIX)
}

impl Lab {
    fn new(name: &str) -> Self {
        assert_eq!(
            std::env::var("ALP_LOOP_TEST").as_deref(),
            Ok("1"),
            "set ALP_LOOP_TEST=1 on a computer for tests"
        );
        let dir = PathBuf::from(format!("/var/tmp/alp-grow-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let lab = Lab {
            outer: dir.join("outer"),
            mnt: dir.join("pool").to_string_lossy().into_owned(),
            crypt: false,
            dir,
        };
        fs::create_dir(&lab.outer).unwrap();
        let o = lab.attach(&lab.file("outer.img", 24 * GIB));
        lab.own(&o);
        sh("mkfs.btrfs", &["-q", &o]);
        sh("mount", &["-t", "btrfs", &o, &lab.outer.to_string_lossy()]);
        sh(
            "btrfs",
            &[
                "subvolume",
                "create",
                &lab.outer.join("disks").to_string_lossy(),
            ],
        );
        lab
    }

    fn file(&self, name: &str, size: u64) -> PathBuf {
        let p = self.dir.join(name);
        fs::File::create_new(&p).unwrap().set_len(size).unwrap();
        p
    }

    fn disk(&self, name: &str) -> PathBuf {
        self.outer.join("disks").join(name)
    }

    fn make_disk(&self, name: &str, size: u64) -> String {
        let p = self.disk(name);
        fs::File::create_new(&p).unwrap().set_len(size).unwrap();
        self.attach(&p)
    }

    /// Straight through to the file, so that a frozen copy of it holds what
    /// a disk would hold after a power cut.
    fn attach(&self, file: &Path) -> String {
        sh(
            "losetup",
            &["-f", "--show", "--direct-io=on", &file.to_string_lossy()],
        )
    }

    fn detach(&self, dev: &str) {
        self.own(dev);
        sh("losetup", &["-d", dev]);
    }

    /// Stops the test unless `dev` is a loop device on a file of ours.
    fn own(&self, dev: &str) {
        let n = dev.strip_prefix("/dev/loop").unwrap_or("x");
        assert!(
            !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()),
            "{dev} is not a loop device"
        );
        let file = sh("losetup", &["-nO", "BACK-FILE", dev]);
        assert!(
            Path::new(&file).starts_with(&self.dir),
            "{dev} is not one of this test's files: {file}"
        );
    }

    /// Stops the test unless the mapping `dev` lies on one of our files.
    fn own_mapping(&self, dev: &str) {
        let status = sh("cryptsetup", &["status", dev]);
        let on = status
            .lines()
            .find_map(|l| l.trim().strip_prefix("device:"))
            .unwrap_or_default();
        self.own(on.trim());
    }

    fn guard(&self) -> Guard<'_> {
        Guard {
            lab: self,
            r: System,
        }
    }

    /// The files' checksums, by name: hidden folders and what is in them too.
    fn sums(&self) -> String {
        self.sums_or("false")
    }

    /// `or`: what a file that cannot be read means.
    fn sums_or(&self, or: &str) -> String {
        let find = "find . -type f -exec sha256sum {} +";
        let all = format!("cd {}/@archive && {{ {find} || {or}; }}", self.mnt);
        sh("sh", &["-c", &all])
    }

    /// Every file of `want` still reads back the same.
    fn check(&self, want: &str, when: &str) {
        // Read from the disks, not from memory.
        fs::write("/proc/sys/vm/drop_caches", "3").unwrap();
        let have = self.sums_or("true");
        for l in want.lines() {
            assert!(have.lines().any(|h| h == l), "{when}: {l} is not there");
        }
    }

    /// How everything is kept, once btrfs has counted the last writes.
    fn kept(&self) -> grow::Kept {
        sh("btrfs", &["filesystem", "sync", &self.mnt]);
        grow::kept(&self.mnt, &mut self.guard()).unwrap()
    }

    fn write(&self, name: &str, mib: usize) {
        use std::io::{Read, Write};
        let mut buf = vec![0u8; mib << 20];
        fs::File::open("/dev/urandom")
            .unwrap()
            .read_exact(&mut buf)
            .unwrap();
        let mut f = fs::File::create(format!("{}/@archive/{name}", self.mnt)).unwrap();
        f.write_all(&buf).unwrap();
        f.sync_all().unwrap();
    }

    /// Until not even a small file goes in: `fill0`, `fill1`, … How many.
    fn fill(&self) -> usize {
        let mut n = 0;
        for mib in [100usize, 20, 1] {
            while std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.write(&format!("fill{n}"), mib);
            }))
            .is_ok()
            {
                n += 1;
            }
            let _ = fs::remove_file(format!("{}/@archive/fill{n}", self.mnt));
            n += 1;
        }
        sh("btrfs", &["filesystem", "sync", &self.mnt]);
        n
    }

    /// The disk of `file` as it is now comes back later, in place of itself.
    fn freeze(&self, file: &str, copy: &str) {
        let (from, to) = (self.disk(file), self.disk(copy));
        sh(
            "cp",
            &[
                "--reflink=always",
                &from.to_string_lossy(),
                &to.to_string_lossy(),
            ],
        );
    }

    /// The power goes now: all disks at one instant, in a folder of their own.
    fn cut(&self, name: &str) -> PathBuf {
        let (from, to) = (self.outer.join("disks"), self.outer.join(name));
        let (f, t) = (from.to_string_lossy(), to.to_string_lossy());
        sh("btrfs", &["subvolume", "snapshot", &f, &t]);
        to
    }

    fn close(&self) {
        pool::close(0, &self.mnt, &mut self.guard()).unwrap();
    }

    /// `btrfs balance` as the unit runs it.
    fn balance(&self, what: &str) -> std::process::Child {
        let args = if what == "resume" {
            vec!["balance".into(), "resume".into(), self.mnt.clone()]
        } else {
            grow::start_args(false, &self.mnt)
        };
        Command::new("btrfs").args(args).spawn().unwrap()
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let run = |c: &str, a: &[&str]| {
            Command::new(c)
                .args(a)
                .output()
                .is_ok_and(|o| o.status.success())
        };
        for _ in 0..3 {
            run("umount", &[&self.mnt]);
        }
        // What `as_udev_knows` wrote: the next test gets the same numbers.
        if !Path::new("/run/udev/control").exists() {
            for e in fs::read_dir("/run/udev/data")
                .into_iter()
                .flatten()
                .flatten()
            {
                if e.file_name().to_string_lossy().starts_with("b7:") {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
        if self.crypt {
            for i in 0..pool::MAPPINGS {
                run("cryptsetup", &["close", &mapping(i)]);
            }
        }
        let ours = |all: bool| {
            let list = Command::new("losetup")
                .args(["-nO", "NAME,BACK-FILE"])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .unwrap_or_default();
            for l in list.lines() {
                let Some((dev, file)) = l.trim().split_once(char::is_whitespace) else {
                    continue;
                };
                let file = Path::new(file.trim());
                if file.starts_with(&self.dir) && (all || file.starts_with(&self.outer)) {
                    run("losetup", &["-d", dev]);
                }
            }
        };
        ours(false);
        run("umount", &[&self.outer.to_string_lossy()]);
        ours(true);
        // Only our own folder, and only once nothing is mounted below it.
        let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        if !mounts.contains(&*self.dir.to_string_lossy()) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

/// The real programs, after a look at the devices they would touch.
struct Guard<'a> {
    lab: &'a Lab,
    r: System,
}

impl Run for Guard<'_> {
    fn run(&mut self, program: &str, args: &[String], stdin: Option<&[u8]>) -> Out {
        let made_up = |a: &&String| !a.starts_with("/dev/loop-");
        for a in args.iter().filter(|a| a.contains("/dev/")).filter(made_up) {
            // `dd` only ever reads here.
            if program == "dd" && a == "of=/dev/null" {
                continue;
            }
            let from = a.strip_prefix("if=").filter(|_| program == "dd");
            let a = &from.map_or_else(|| a.clone(), str::to_string);
            match a.strip_prefix("/dev/mapper/") {
                Some(_) => {
                    let looks = program == "test" && !Path::new(a).exists();
                    assert!(looks || self.lab.crypt);
                    assert!((0..pool::MAPPINGS).any(|i| mapping(i) == **a));
                    // Not open yet, or closed: nothing there to touch.
                    if Path::new(a).exists() {
                        self.lab.own_mapping(a);
                    }
                }
                None => self.lab.own(a),
            }
        }
        let known = [
            "blkid",
            "btrfs",
            "cryptsetup",
            "dd",
            "lsblk",
            "mkdir",
            "mkfs.btrfs",
            "mount",
            "mountpoint",
            "sleep",
            "test",
            "touch",
            "udevadm",
            "umount",
            "wipefs",
        ];
        assert!(known.contains(&program), "{program} is not known here");
        self.r.run(program, args, stdin)
    }
}

/// A container has no udev: write down what it knows of the disk `dev`, where
/// `lsblk` looks for it.
fn as_udev_knows(dev: &str) {
    if Path::new("/run/udev/control").exists() {
        return;
    }
    let id = sh("blkid", &["-p", "-o", "value", "-s", "UUID", dev]);
    let number = sh("lsblk", &["-dnro", "MAJ:MIN", dev]);
    fs::create_dir_all("/run/udev/data").unwrap();
    let text = format!("I:1\nE:ID_FS_TYPE=btrfs\nE:ID_FS_UUID_ENC={id}\n");
    fs::write(format!("/run/udev/data/b{number}"), text).unwrap();
    assert_eq!(sh("lsblk", &["-dnro", "UUID", dev]), id);
}

/// udev tells the kernel about the disk `old` right before every mount.
struct Udev<'a> {
    old: String,
    /// It is so new that nobody holds it back, and somebody looks into the
    /// mount at once: it cannot be unmounted.
    busy: bool,
    r: Guard<'a>,
}

impl Run for Udev<'_> {
    fn run(&mut self, program: &str, args: &[String], stdin: Option<&[u8]>) -> Out {
        if program == "mount" {
            sh("btrfs", &["device", "scan", &self.old]);
        }
        if program == "lsblk" && self.busy {
            return Out {
                stdout: String::new(),
                ..self.r.run(program, args, stdin)
            };
        }
        if program == "umount" && self.busy {
            let _in_it = fs::File::open(&self.r.lab.mnt).unwrap();
            return self.r.run(program, args, stdin);
        }
        self.r.run(program, args, stdin)
    }
}

fn plan() -> PoolPlan {
    PoolPlan {
        members: vec![PoolMember::ExistingPartition {
            disk: DiskId("a".into()),
            partition_uuid: "a".into(),
        }],
        data_profile: RaidProfile::Single,
        metadata_profile: RaidProfile::Dup,
        usable_bytes: 1,
        protection: Protection::BitRotOnly,
    }
}

/// A one-disk archive with some files, open.
fn one_disk(lab: &Lab, mib: usize) -> (String, String) {
    let a = lab.make_disk("a.img", 3 * GIB);
    pool::create_plain(
        &plan(),
        std::slice::from_ref(&a),
        &lab.mnt,
        &mut lab.guard(),
    )
    .unwrap();
    for i in 0..12 {
        lab.write(&format!("f{i}"), mib);
    }
    // A locked folder inside the archive is files like any others.
    fs::create_dir_all(format!("{}/@archive/.alp-secret/data/d", lab.mnt)).unwrap();
    lab.write(".alp-secret/data/d/x", 20);
    let sums = lab.sums();
    assert!(sums.contains("/.alp-secret/data/d/x"));
    (a, sums)
}

fn facts(lab: &Lab, way: Way) -> Facts {
    let r = &mut lab.guard();
    Facts {
        way,
        disks: grow::devices(&lab.mnt, r).unwrap().len(),
        leaving: None,
        kept: lab.kept(),
        balance: grow::balance(&lab.mnt, r).unwrap(),
        here: true,
        lost: false,
        reopened: false,
        may_work: true,
        working: false,
    }
}

/// Do what [`grow::next`] says until it says Finish.
fn to_the_end(lab: &Lab, way: Way) {
    let t = Instant::now();
    loop {
        assert!(t.elapsed() < Duration::from_secs(60), "never finished");
        match grow::next(facts(lab, way)) {
            Step::Finish => return,
            Step::Start if way == Way::One => {
                let r = &mut lab.guard();
                let list = grow::devices(&lab.mnt, r).unwrap();
                let first = list.into_iter().find_map(|d| d.path).unwrap();
                assert!(grow::to_one(&lab.mnt, &first, r).unwrap());
            }
            Step::Start => assert!(lab.balance("start").wait().unwrap().success()),
            Step::Resume => assert!(lab.balance("resume").wait().unwrap().success()),
            s => panic!("{s:?} while finishing"),
        }
    }
}

#[test]
#[ignore = "needs root, btrfs and loop devices; see the top of the file"]
fn a_second_disk_joins_is_pulled_out_comes_back_and_holds_everything() {
    let lab = Lab::new("whole");
    let (a, sums) = one_disk(&lab, 60);
    let b = lab.make_disk("b.img", 3 * GIB);
    let r = &mut lab.guard();

    assert_eq!(grow::next(facts(&lab, Way::Both)), Step::Join);
    grow::add(&lab.mnt, &b, r).unwrap();
    grow::hold(&lab.mnt, r).unwrap();
    assert_eq!(grow::balance(&lab.mnt, r), Some(Balance::Paused));
    // New files go to both disks from now on, though the copy waits.
    let before = lab.kept();
    lab.write("while-paused", 40);
    let after = lab.kept();
    assert!(after.both - before.both >= 40 << 20, "{before:?} {after:?}");
    let sums = format!("{sums}\n{}", lab.sums());

    // A restart: the place is kept, nothing goes on by itself.
    lab.close();
    assert_eq!(
        pool::open_joining(&a, Some(&b), None, &lab.mnt, r).unwrap(),
        Opened::Full
    );
    assert_eq!(grow::balance(&lab.mnt, r), Some(Balance::Paused));
    lab.check(&sums, "after a restart");

    // The program is killed half way: btrfs forgets the conversion, and
    // the next step starts it again.
    let mut p = lab.balance("resume");
    std::thread::sleep(Duration::from_millis(150));
    p.kill().unwrap();
    p.wait().unwrap();
    let f = facts(&lab, Way::Both);
    if !f.kept.mirrored() {
        assert_eq!(f.balance, Balance::None);
        assert_eq!(grow::next(f), Step::Start);
        assert_eq!(
            grow::next(Facts {
                may_work: false,
                ..f
            }),
            Step::Hold
        );
    }
    lab.check(&sums, "after a kill");
    grow::hold(&lab.mnt, r).unwrap();

    // The new disk is gone at the next start: read-only, everything there.
    lab.close();
    lab.detach(&b);
    assert!(matches!(
        pool::open_joining(&a, None, None, &lab.mnt, r).unwrap(),
        Opened::Degraded { .. }
    ));
    lab.check(&sums, "without the new disk");
    lab.close();

    // It comes back and the copy ends.
    let b = lab.attach(&lab.disk("b.img"));
    assert_eq!(
        pool::open_joining(&a, Some(&b), None, &lab.mnt, r).unwrap(),
        Opened::Full
    );
    to_the_end(&lab, Way::Both);
    lab.check(&sums, "with both disks");
    assert_eq!(grow::errors(&lab.mnt, &b, r), Some(0));

    // The proof of a second copy: the first disk is gone, the new one alone
    // has every file.
    lab.close();
    lab.detach(&a);
    let only_b = [(b.clone(), true), ("/dev/loop-gone".to_string(), false)];
    pool::open_plain(&only_b, 1, &lab.mnt, r).unwrap();
    lab.check(&sums, "from the new disk alone");
}

#[test]
#[ignore = "needs root, btrfs and loop devices; see the top of the file"]
fn going_back_to_one_disk_loses_nothing() {
    let lab = Lab::new("back");
    let (a, sums) = one_disk(&lab, 60);
    let b = lab.make_disk("b.img", 3 * GIB);
    let r = &mut lab.guard();
    grow::add(&lab.mnt, &b, r).unwrap();
    let mut p = lab.balance("start");
    std::thread::sleep(Duration::from_millis(300));
    r.run(
        "btrfs",
        &["balance".into(), "pause".into(), lab.mnt.clone()],
        None,
    );
    p.wait().unwrap();
    lab.write("late", 40);
    lab.close();
    let older = |a: &str, new: &str| pool::first_is_older(a, new, None, &lab.mnt, &mut lab.guard());
    assert_eq!(older(&a, &b), Some(false));

    // It drops out in the last moment, and files go on to the new disk alone.
    lab.freeze("a.img", "a-then.img");
    assert_eq!(
        pool::open_joining(&a, Some(&b), None, &lab.mnt, r).unwrap(),
        Opened::Full
    );
    assert_eq!(older(&a, &b), None, "it is open");
    lab.write("last", 40);
    let sums = format!("{sums}\n{}", lab.sums());
    lab.close();
    lab.detach(&a);
    let a = lab.attach(&lab.disk("a-then.img"));
    assert_eq!(older(&a, &b), Some(true));
    let blank = lab.make_disk("blank.img", GIB);
    assert_eq!(older(&a, &blank), None);
    // Alone it opens like a whole one: nobody else would say it.
    pool::open_without(&a, None, &lab.mnt, r).unwrap();
    assert!(!lab.sums().contains("/last"));
    sh("umount", &[&lab.mnt]);
    lab.detach(&a);
    fs::remove_file(lab.disk("a-then.img")).unwrap();
    lab.freeze("a.img", "a-whole.img");
    let a = lab.attach(&lab.disk("a-whole.img"));
    assert_eq!(older(&a, &b), Some(false));

    // The new disk is still connected and must not join by itself.
    pool::open_without(&a, None, &lab.mnt, r).unwrap();
    let d = grow::devices(&lab.mnt, r).unwrap();
    assert_eq!(d.iter().filter(|d| d.path.is_none()).count(), 1, "{d:?}");
    grow::unmark(&b, r).unwrap();
    grow::forget_balance(&lab.mnt, r).unwrap();
    lab.write("later", 20);
    let sums = format!("{sums}\n{}", lab.sums());
    to_the_end(&lab, Way::One);
    let gone = grow::devices(&lab.mnt, r)
        .unwrap()
        .into_iter()
        .find(|d| d.path.is_none())
        .unwrap();
    grow::remove(&lab.mnt, gone.id, r).unwrap();
    lab.check(&sums, "back on one disk");
    lab.close();
    assert_eq!(
        pool::open_plain(&[(a, true)], 0, &lab.mnt, r).unwrap(),
        Opened::Full
    );
    lab.check(&sums, "opened as one disk");
    assert_eq!(grow::devices(&lab.mnt, r).unwrap().len(), 1);
    // The way in again: the same disk, once more.
    grow::add(&lab.mnt, &b, r).unwrap();
    to_the_end(&lab, Way::Both);
    lab.check(&sums, "added once more");
}

/// Power cuts at a dozen moments of adding and copying: both files frozen at
/// one instant while btrfs works, then opened as after a restart.
#[test]
#[ignore = "needs root, btrfs and loop devices; see the top of the file"]
fn a_power_cut_at_any_moment_loses_nothing() {
    let lab = Lab::new("cut");
    let (a, sums) = one_disk(&lab, 35);
    let b = lab.make_disk("b.img", 3 * GIB);
    let r = &mut lab.guard();
    let cut = |n: usize| lab.cut(&format!("cut{n}"));
    // The first ones while the disk is being added.
    let adding = {
        let (mnt, b) = (lab.mnt.clone(), b.clone());
        lab.own(&b);
        std::thread::spawn(move || grow::add(&mnt, &b, &mut System).unwrap())
    };
    for n in 0..3 {
        cut(n);
    }
    adding.join().unwrap();
    let mut p = lab.balance("start");
    let mut cuts = 3;
    while p.try_wait().unwrap().is_none() && cuts < 14 {
        cut(cuts);
        cuts += 1;
        std::thread::sleep(Duration::from_millis(60));
    }
    p.wait().unwrap();
    lab.close();
    lab.detach(&a);
    lab.detach(&b);

    let mut seen = std::collections::BTreeSet::new();
    for n in 0..cuts {
        let at = lab.outer.join(format!("cut{n}"));
        let a = lab.attach(&at.join("a.img"));
        // First without the new disk: nothing may depend on it.
        let how = pool::open_joining(&a, None, None, &lab.mnt, r).unwrap();
        lab.check(&sums, &format!("cut {n}, the first disk alone, {how:?}"));
        lab.close();
        let b = lab.attach(&at.join("b.img"));
        let how = pool::open_joining(&a, Some(&b), None, &lab.mnt, r).unwrap();
        assert_eq!(how, Opened::Full, "cut {n}");
        lab.check(&sums, &format!("cut {n}, both disks"));
        let f = facts(&lab, Way::Both);
        seen.insert(format!("{:?}", grow::next(f)));
        if grow::next(f) == Step::Join {
            grow::add(&lab.mnt, &b, r).unwrap();
        }
        to_the_end(&lab, Way::Both);
        lab.check(&sums, &format!("cut {n}, copied to the end"));
        lab.close();
        lab.detach(&a);
        lab.detach(&b);
        // Or the outer file system fills up with the diverging copies.
        sh(
            "btrfs",
            &["subvolume", "delete", "-c", &at.to_string_lossy()],
        );
    }
    eprintln!("{cuts} cuts, next steps seen: {seen:?}");
}

/// The encrypted kind: the new disk opens with the pool's key, the password
/// and the words, joins, and holds everything alone.
#[test]
#[ignore = "needs root, btrfs, loop devices and dm-crypt; see the top of the file"]
fn an_encrypted_pool_gets_its_second_disk() {
    use alp_crypto::keys::PoolKey;
    let mut lab = Lab::new("crypt");
    assert!(
        !Path::new(&mapping(0)).exists() && !Path::new(&mapping(1)).exists(),
        "an ALP-Archive is open on this computer"
    );
    lab.crypt = true;
    let lab = lab;
    let (key, words) = (PoolKey::generate().unwrap(), "one two three four");
    let a = lab.make_disk("a.img", 3 * GIB);
    let b = lab.make_disk("b.img", 3 * GIB);
    let r = &mut lab.guard();
    pool::create(&plan(), std::slice::from_ref(&a), &key, &lab.mnt, r).unwrap();
    pool::add_recovery(r, &a, &key, words, 2).unwrap();
    for i in 0..12 {
        lab.write(&format!("f{i}"), 60);
    }
    let sums = lab.sums();

    let dev = grow::lock_member(&b, 1, &key, r).unwrap();
    assert_eq!(dev, mapping(1));
    pool::add_password(r, &b, &key, "a password", 3).unwrap();
    pool::add_recovery(r, &b, &key, words, 2).unwrap();
    assert!(pool::test_password(r, &b, "a password", 3).unwrap());
    assert!(pool::test_recovery(r, &b, words, 2).unwrap());
    assert!(!pool::test_recovery(r, &b, "other words", 2).unwrap());

    // A power cut before btrfs knows the disk: opened, and joined then.
    pool::close(2, &lab.mnt, r).unwrap();
    let open = |new: Option<&str>| {
        pool::open_joining(&a, new, Some(&key), &lab.mnt, &mut lab.guard()).unwrap()
    };
    assert_eq!(open(Some(&b)), Opened::Full);
    assert_eq!(grow::next(facts(&lab, Way::Both)), Step::Join);
    grow::add(&lab.mnt, &mapping(1), r).unwrap();
    grow::hold(&lab.mnt, r).unwrap();

    // Restarted half way, with the disk and without it.
    pool::close(2, &lab.mnt, r).unwrap();
    assert!(matches!(open(None), Opened::Degraded { .. }));
    lab.check(&sums, "without the new disk");
    pool::close(2, &lab.mnt, r).unwrap();
    assert_eq!(open(Some(&b)), Opened::Full);
    to_the_end(&lab, Way::Both);
    lab.check(&sums, "on both disks");
    pool::close(2, &lab.mnt, r).unwrap();

    // Which one missed something is asked without the pool.
    let older = |a: &str| pool::first_is_older(a, &b, Some(&key), &lab.mnt, &mut lab.guard());
    assert_eq!(older(&a), Some(false));
    lab.freeze("a.img", "a-then.img");
    assert_eq!(open(Some(&b)), Opened::Full);
    lab.write("last", 4);
    pool::close(2, &lab.mnt, r).unwrap();
    let then = lab.attach(&lab.disk("a-then.img"));
    assert_eq!(older(&then), Some(true));
    assert!(!Path::new(&mapping(1)).exists(), "left open");
    pool::close(2, &lab.mnt, r).unwrap();

    // The second disk alone.
    let gone = [("/dev/loop-gone".to_string(), false), (b.clone(), true)];
    pool::open(&gone, 1, &key, &lab.mnt, r).unwrap();
    lab.check(&sums, "from the second disk alone");
    pool::close(2, &lab.mnt, r).unwrap();
    // Not encrypted by accident: no file system shows on the disk itself.
    assert_eq!(
        sh("blkid", &["-p", "-o", "value", "-s", "TYPE", &b]),
        "crypto_LUKS"
    );
}

const HARD: u64 = 3 * GIB;

/// A whole mirror with some files, closed, and its id.
fn mirror(lab: &Lab, mib: usize) -> (String, String, String, String) {
    let (a, sums) = one_disk(lab, mib);
    let b = lab.make_disk("b.img", HARD);
    grow::add(&lab.mnt, &b, &mut lab.guard()).unwrap();
    to_the_end(lab, Way::Both);
    let id = sh("findmnt", &["-no", "UUID", &lab.mnt]);
    lab.close();
    (a, b, id, sums)
}

/// What the unit `alp-pool-copy@replace` does (`alp_live::diskadd`).
fn copy_replace(lab: &Lab, ours: &[String]) -> Result<bool, String> {
    let r = &mut lab.guard();
    if !grow::make_room(&lab.mnt, &ours[0], r).unwrap() {
        return Err("No space left".into());
    }
    let list = grow::usage(&lab.mnt, r).unwrap();
    let ids: Vec<u64> = grow::strays(&list, ours).iter().map(|d| d.id).collect();
    grow::move_off(&lab.mnt, &ids, r).map_err(|e| e.detail)
}

fn replace_facts(lab: &Lab, ours: &[String]) -> Facts {
    let list = grow::usage(&lab.mnt, &mut lab.guard()).unwrap();
    let strays = grow::strays(&list, ours);
    let left = strays.iter().map(|d| d.taken).sum();
    let first = grow::at(&list, &ours[0]).unwrap().taken;
    let f = facts(lab, Way::Replace);
    Facts {
        disks: list.len() - strays.len(),
        leaving: (!strays.is_empty()).then_some(left),
        kept: f.kept.without(left, first),
        ..f
    }
}

/// Do what [`grow::next`] says until the new disk has everything.
fn replace_to_the_end(lab: &Lab, ours: &[String]) {
    let t = Instant::now();
    loop {
        assert!(t.elapsed() < Duration::from_secs(90), "never finished");
        let f = replace_facts(lab, ours);
        let r = &mut lab.guard();
        match grow::next(f) {
            Step::Finish => return,
            Step::Start => {
                assert!(f.kept.percent() < 100, "{f:?}");
                grow::forget_balance(&lab.mnt, r).unwrap();
                if f.leaving.is_some() {
                    assert!(copy_replace(lab, ours).unwrap());
                } else {
                    let p = lab.balance("start").wait().unwrap();
                    assert!(p.success());
                }
            }
            Step::Drop => {
                grow::forget_balance(&lab.mnt, r).unwrap();
                let list = grow::usage(&lab.mnt, r).unwrap();
                for d in grow::strays(&list, ours) {
                    grow::remove(&lab.mnt, d.id, r).unwrap();
                }
            }
            s => panic!("{s:?} while finishing"),
        }
    }
}

/// The mirror `pair` is whole: opened as one, both disks compared, and each
/// disk alone has every file.
fn whole(lab: &Lab, pair: &[String; 2], sums: &str) {
    let r = &mut lab.guard();
    let gone = ("/dev/loop-gone".to_string(), false);
    let there = |d: &String| (d.clone(), true);
    let both = [there(&pair[0]), there(&pair[1])];
    assert_eq!(
        pool::open_plain(&both, 1, &lab.mnt, r).unwrap(),
        Opened::Full
    );
    let how = sh("findmnt", &["-no", "OPTIONS", &lab.mnt]);
    assert!(!how.contains("degraded") && how.contains("rw"), "{how}");
    sh("btrfs", &["scrub", "start", "-B", &lab.mnt]);
    assert_eq!(grow::any_error(&lab.mnt, pair, r), Some(false));
    lab.check(sums, "both disks");
    lab.close();
    for d in pair {
        let members = [there(d), gone.clone()];
        pool::open_plain(&members, 1, &lab.mnt, r).unwrap();
        lab.check(sums, &format!("{d} alone"));
        lab.close();
    }
}

/// Either disk breaks, with the last files still only in the log. A smaller
/// new disk takes its place while the archive is in use. The old one comes
/// back in between and once more at the end: not a byte of it changes.
#[test]
#[ignore = "needs root, btrfs and loop devices; see the top of the file"]
fn a_broken_disk_is_replaced_whichever_it_is() {
    for lost in [0, 1] {
        let lab = Lab::new(&format!("replace{lost}"));
        let (a, b, id, first) = mirror(&lab, 35);
        let r = &mut lab.guard();
        let pair = [a, b];
        let both = pair.clone().map(|d| (d, true));
        pool::open_plain(&both, 1, &lab.mnt, r).unwrap();
        sh("btrfs", &["filesystem", "sync", &lab.mnt]);
        for i in 0..20 {
            // Synced one by one: in the log, not in the trees.
            lab.write(&format!("last{i}"), 1);
        }
        let sums = lab.sums();
        // The power goes, and one of the two never comes back.
        let frozen = lab.cut("frozen");
        lab.close();
        pair.iter().for_each(|d| lab.detach(d));
        let names = ["a.img", "b.img"];
        let good = lab.attach(&frozen.join(names[1 - lost]));
        assert_ne!(
            sh("btrfs", &["inspect-internal", "dump-super", &good])
                .lines()
                .find_map(|l| l.strip_prefix("log_root\t"))
                .map(str::trim),
            Some("0")
        );
        let old_file = frozen.join(names[lost]);
        let old_sum = || sh("sha256sum", &[&old_file.to_string_lossy()]);
        let old_was = old_sum();

        // As it opens without it: only to look, and what can be told then.
        let gone = ("/dev/loop-gone".to_string(), false);
        let left = [(good.clone(), true), gone];
        pool::open_plain(&left, 1, &lab.mnt, r).unwrap();
        let list = grow::usage(&lab.mnt, r).unwrap();
        let strays = grow::strays(&list, std::slice::from_ref(&good));
        assert_eq!((strays.len(), strays[0].size), (1, HARD));
        assert_eq!(grow::at(&list, &good).unwrap().size, HARD);
        lab.close();

        // Chosen, but not joined; then with it.
        let new = lab.make_disk("c.img", 2 * GIB);
        let how = pool::open_replacing(&good, None, None, &id, &lab.mnt, r).unwrap();
        assert!(matches!(how, Opened::Degraded { .. }), "{how:?}");
        // The last files are in the log, which only a writable pool replays.
        lab.check(&first, "without the new disk");
        lab.close();
        let ours = [good.clone(), new.clone()];
        let open = || {
            pool::open_replacing(&good, Some(&new), None, &id, &lab.mnt, &mut lab.guard()).unwrap()
        };
        assert_eq!(open(), Opened::Full);
        lab.check(&sums, "joined");
        grow::clear_errors(&lab.mnt, r).unwrap();
        // Used at once, and the old one is plugged in again.
        lab.write("during", 40);
        let old = lab.attach(&old_file);
        let _ = r.run(
            "btrfs",
            &["device".into(), "scan".into(), old.clone()],
            None,
        );
        let sums = format!("{sums}\n{}", lab.sums());
        // A part of the way, then closed and opened with the old one there.
        let half = std::thread::scope(|s| {
            let p = s.spawn(|| copy_replace(&lab, &ours));
            std::thread::sleep(Duration::from_millis(400));
            sh_may("btrfs", &["balance", "pause", &lab.mnt]);
            p.join().unwrap()
        });
        lab.write("between", 10);
        let sums = format!("{sums}\n{}", lab.sums());
        lab.close();
        let _ = r.run(
            "btrfs",
            &["device".into(), "scan".into(), old.clone()],
            None,
        );
        assert_eq!(open(), Opened::Full, "{half:?}");
        let how = sh("findmnt", &["-no", "OPTIONS", &lab.mnt]);
        assert!(how.contains("degraded"), "{how}");
        lab.check(&sums, "opened half way");
        let f = replace_facts(&lab, &ours);
        eprintln!("disk {lost} lost, half way: {half:?} {}%", f.kept.percent());
        replace_to_the_end(&lab, &ours);
        lab.check(&sums, "replaced");
        assert_eq!(grow::devices(&lab.mnt, r).unwrap().len(), 2);
        assert_eq!(grow::any_error(&lab.mnt, &ours, r), Some(false));
        lab.close();
        // As alpd opens it the last time, before the record says it is whole.
        assert_eq!(open(), Opened::Full);
        let how = sh("findmnt", &["-no", "OPTIONS", &lab.mnt]);
        assert!(!how.contains("degraded") && how.contains("rw"), "{how}");
        lab.close();

        whole(&lab, &ours, &sums);
        // Of the three, the archive is these two (opened again after the
        // system disk was lost, ADR 0072).
        let found: Vec<_> = [&old, &good, &new]
            .iter()
            .map(|d| ((*d).clone(), alp_storage::whole::member(r, d).unwrap()))
            .collect();
        let mut of = alp_storage::whole::of_archive(&id, &found).unwrap();
        of.0.sort();
        let mut want = ours.to_vec();
        want.sort();
        assert_eq!(of, (want, 0));
        lab.detach(&old);
        assert_eq!(old_sum(), old_was, "the old disk was written to");
    }
}

/// The replaced disk of an unencrypted archive was used on another computer
/// until it looked newer than the good ones. It is plugged in again, and udev
/// is as quick as it can be: the archive still opens from its own disks.
#[test]
#[ignore = "needs root, btrfs and loop devices; see the top of the file"]
fn a_replaced_disk_used_elsewhere_never_comes_back() {
    let lab = Lab::new("elsewhere");
    let (good, old, id, _) = mirror(&lab, 20);
    let new = lab.make_disk("c.img", 2 * GIB);
    let ours = [good.clone(), new.clone()];
    let r = &mut lab.guard();
    let udev = &mut Udev {
        old: old.clone(),
        busy: false,
        r: lab.guard(),
    };
    let sum = || sh("sha256sum", &[&lab.disk("b.img").to_string_lossy()]);
    let was = sum();
    for d in [&good, &old] {
        as_udev_knows(d);
    }
    // While it is replaced: opened again and again, and written to.
    let mut sums = String::new();
    for i in 0..3 {
        let how = pool::open_replacing(&good, Some(&new), None, &id, &lab.mnt, udev);
        assert_eq!(how.unwrap(), Opened::Full);
        lab.write(&format!("new{i}"), 20);
        sums = lab.sums();
        lab.close();
        assert_eq!(sum(), was, "the old disk was written to");
    }
    pool::open_replacing(&good, Some(&new), None, &id, &lab.mnt, r).unwrap();
    replace_to_the_end(&lab, &ours);
    lab.close();

    used_elsewhere(&lab, &old, &good);

    let was = sum();
    let there = |d: &String| (d.clone(), true);
    let both = [there(&good), there(&new)];
    let how = pool::open_plain(&both, 1, &lab.mnt, udev).unwrap();
    assert_eq!(how, Opened::Full);
    lab.check(&sums, "opened with the old one there");
    let list = grow::devices(&lab.mnt, r).unwrap();
    assert_eq!((list.len(), grow::strays(&list, &ours).len()), (2, 0));
    lab.write("after", 10);
    let sums = format!("{sums}\n{}", lab.sums());
    lab.close();
    assert_eq!(sum(), was, "the old disk was written to");

    // It got in, and cannot be put out at once: never taken for whole.
    udev.busy = true;
    let how = pool::open_plain(&both, 1, &lab.mnt, udev);
    assert!(how.is_err(), "{how:?}");
    assert!(pool::in_use(&old), "nothing got in: this tests nothing");
    let is = || sh("findmnt", &["-no", "OPTIONS", &lab.mnt]);
    assert!(is().starts_with("ro"), "{}", is());
    // The next opening does.
    let how = pool::open_plain(&both, 1, &lab.mnt, r).unwrap();
    assert!(!pool::in_use(&old) && is().starts_with("rw"), "{}", is());
    assert_eq!(how, Opened::Full);
    lab.check(&sums, "opened once more");
    lab.close();
    lab.detach(&old);
    whole(&lab, &ours, &sums);
}

fn sh_may(cmd: &str, args: &[&str]) {
    let _ = Command::new(cmd).args(args).output();
}

/// The disk `old` is used on another computer until it looks newer than
/// `good`.
fn used_elsewhere(lab: &Lab, old: &str, good: &str) {
    let generation = |d: &str| -> u64 {
        let text = sh("btrfs", &["inspect-internal", "dump-super", d]);
        let line = text.lines().find_map(|l| l.strip_prefix("generation\t"));
        line.unwrap().trim().parse().unwrap()
    };
    lab.own(old);
    sh("btrfs", &["device", "scan", "--forget"]);
    sh("mount", &["-o", "degraded", old, &lab.mnt]);
    while generation(old) < generation(good) + 20 {
        lab.write("elsewhere", 1);
        sh("btrfs", &["filesystem", "sync", &lab.mnt]);
    }
    lab.close();
}

fn is_mounted_with(lab: &Lab) -> String {
    sh("findmnt", &["-no", "OPTIONS", &lab.mnt])
}

/// The rest of going on with the disk `good` alone, as `alp_live::diskadd`
/// does it. `false`: no room to work now, or it ran out of room on the way.
fn alone_to_the_end(lab: &Lab, good: &str) -> bool {
    let r = &mut lab.guard();
    if grow::next(facts(lab, Way::One)) == Step::Start {
        match grow::to_one(&lab.mnt, good, r) {
            Ok(done) => assert!(done),
            Err(e) if e.detail.contains("No space left") => return false,
            Err(e) => panic!("{e}"),
        }
    }
    to_the_end(lab, Way::One);
    let list = grow::usage(&lab.mnt, r).unwrap();
    for d in grow::strays(&list, &[good.to_string()]) {
        grow::remove(&lab.mnt, d.id, r).unwrap();
    }
    true
}

/// `good` is a normal archive of one disk with all of `sums`: opened as one,
/// nothing missing, everything of btrfs's own kept twice.
fn normal_one_disk(lab: &Lab, good: &str, sums: &str, r: &mut dyn Run) {
    let one = [(good.to_string(), true)];
    assert_eq!(
        pool::open_plain(&one, 0, &lab.mnt, r).unwrap(),
        Opened::Full
    );
    let how = is_mounted_with(lab);
    assert!(how.starts_with("rw") && !how.contains("degraded"), "{how}");
    assert_eq!(grow::devices(&lab.mnt, r).unwrap().len(), 1);
    assert!(lab.kept().single(), "{:?}", lab.kept());
    sh("btrfs", &["scrub", "start", "-B", &lab.mnt]);
    lab.check(sums, "one normal disk");
}

/// Either disk is lost, with the last files still only in the log, and the
/// person goes on with the other one alone. The old one comes back meanwhile,
/// also after it was used elsewhere and looks newer: it never gets in and not
/// a byte of it changes. At the end a new disk can be added as to any archive.
#[test]
#[ignore = "needs root, btrfs and loop devices; see the top of the file"]
fn going_on_with_one_disk_whichever_was_lost() {
    for lost in [0, 1] {
        let lab = Lab::new(&format!("alone{lost}"));
        let (a, b, _, _) = mirror(&lab, 35);
        let r = &mut lab.guard();
        let pair = [a, b];
        let both = pair.clone().map(|d| (d, true));
        pool::open_plain(&both, 1, &lab.mnt, r).unwrap();
        sh("btrfs", &["filesystem", "sync", &lab.mnt]);
        for i in 0..20 {
            lab.write(&format!("last{i}"), 1);
        }
        let sums = lab.sums();
        let frozen = lab.cut("frozen");
        lab.close();
        pair.iter().for_each(|d| lab.detach(d));
        let names = ["a.img", "b.img"];
        let good = lab.attach(&frozen.join(names[1 - lost]));
        let old_file = frozen.join(names[lost]);
        let old_sum = || sh("sha256sum", &[&old_file.to_string_lossy()]);
        let old_was = old_sum();

        pool::open_without(&good, None, &lab.mnt, r).unwrap();
        let how = is_mounted_with(&lab);
        assert!(how.starts_with("rw") && how.contains("degraded"), "{how}");
        lab.check(&sums, "opened alone");
        // Used at once, and the old one is plugged in again.
        for i in 0..5 {
            lab.write(&format!("during{i}"), 40);
        }
        let sums = format!("{sums}\n{}", lab.sums());
        let old = lab.attach(&old_file);
        for d in [&good, &old] {
            as_udev_knows(d);
        }
        sh_may("btrfs", &["device", "scan", &old]);
        // A part of the way, then the power goes.
        std::thread::scope(|s| {
            let p = s.spawn(|| grow::to_one(&lab.mnt, &good, &mut lab.guard()));
            std::thread::sleep(Duration::from_millis(150));
            sh_may("btrfs", &["balance", "pause", &lab.mnt]);
            p.join().unwrap().unwrap();
        });
        lab.write("between", 10);
        let sums = format!("{sums}\n{}", lab.sums());
        lab.close();
        assert_eq!(old_sum(), old_was, "the old disk was written to");
        used_elsewhere(&lab, &old, &good);
        let old_was = old_sum();

        let udev = &mut Udev {
            old: old.clone(),
            busy: false,
            r: lab.guard(),
        };
        pool::open_without(&good, None, &lab.mnt, udev).unwrap();
        assert!(!pool::in_use(&old));
        assert!(!lab.sums().contains("elsewhere"));
        lab.check(&sums, "opened half way");
        eprintln!("disk {lost} lost, half way: {:?}", lab.kept());
        assert!(alone_to_the_end(&lab, &good));
        lab.close();
        // As alpd opens it the last time, before the record says one disk.
        pool::open_without(&good, None, &lab.mnt, udev).unwrap();
        lab.close();
        normal_one_disk(&lab, &good, &sums, udev);
        assert_eq!(old_sum(), old_was, "the old disk was written to");
        // Told about the old one in the very moment of the mount, the kernel
        // takes this one for a copy, which gets no second disk: the next
        // opening puts that right, with the old one still plugged in.
        lab.close();
        let one = [(good.clone(), true)];
        pool::open_plain(&one, 0, &lab.mnt, r).unwrap();
        // Not `findmnt`: it asks udev, which is made up here.
        let id = sh("blkid", &["-p", "-o", "value", "-s", "UUID", &good]);
        assert!(!grow::is_copy(&id));
        lab.detach(&old);

        let new = lab.make_disk("c.img", 2 * GIB);
        grow::add(&lab.mnt, &new, r).unwrap();
        to_the_end(&lab, Way::Both);
        lab.close();
        whole(&lab, &[good, new], &sums);
    }
}

/// Power cuts at up to 40 moments, from the first opening to the last step.
#[test]
#[ignore = "needs root, btrfs and loop devices; see the top of the file"]
fn a_power_cut_while_going_on_alone_loses_nothing() {
    let lab = Lab::new("acut");
    let (a, b, _, sums) = mirror(&lab, 35);
    lab.detach(&b);
    let mut cuts = 0;
    std::thread::scope(|s| {
        let work = s.spawn(|| {
            pool::open_without(&a, None, &lab.mnt, &mut lab.guard()).unwrap();
            assert!(alone_to_the_end(&lab, &a));
        });
        while !work.is_finished() && cuts < 40 {
            lab.cut(&format!("cut{cuts}"));
            cuts += 1;
            std::thread::sleep(Duration::from_millis(20));
        }
        work.join().unwrap();
    });
    lab.cut(&format!("cut{cuts}"));
    cuts += 1;
    lab.close();
    lab.detach(&a);

    let r = &mut lab.guard();
    let mut seen = std::collections::BTreeMap::new();
    for n in 0..cuts {
        let at = lab.outer.join(format!("cut{n}"));
        let a = lab.attach(&at.join("a.img"));
        pool::open_without(&a, None, &lab.mnt, r).unwrap();
        lab.check(&sums, &format!("cut {n}"));
        let step = grow::next(facts(&lab, Way::One));
        *seen.entry(format!("{step:?}")).or_insert(0) += 1;
        assert!(alone_to_the_end(&lab, &a));
        lab.close();
        normal_one_disk(&lab, &a, &sums, r);
        lab.close();
        lab.detach(&a);
        sh(
            "btrfs",
            &["subvolume", "delete", "-c", &at.to_string_lossy()],
        );
    }
    eprintln!("{cuts} cuts, next steps seen: {seen:?}");
}

/// Almost full when the disk is lost: it waits and stays writable, and goes
/// on once something is deleted.
#[test]
#[ignore = "needs root, btrfs and loop devices; see the top of the file"]
fn an_almost_full_archive_goes_on_alone() {
    let lab = Lab::new("afull");
    let (a, b, _, _) = mirror(&lab, 60);
    let both = [(a.clone(), true), (b.clone(), true)];
    pool::open_plain(&both, 1, &lab.mnt, &mut lab.guard()).unwrap();
    let n = lab.fill();
    let sums = lab.sums();
    lab.close();
    lab.detach(&b);
    pool::open_without(&a, None, &lab.mnt, &mut lab.guard()).unwrap();
    let mut waited = 0;
    while !alone_to_the_end(&lab, &a) {
        let how = is_mounted_with(&lab);
        assert!(how.starts_with("rw"), "{how}");
        assert!(waited < n, "never went on");
        let _ = fs::remove_file(format!("{}/@archive/fill{waited}", lab.mnt));
        sh("btrfs", &["filesystem", "sync", &lab.mnt]);
        waited += 1;
    }
    assert!(waited > 0, "it was never full");
    eprintln!("{n} files filled it, {waited} deleted before it went on");
    let left = lab.sums();
    assert!(left.lines().all(|l| sums.contains(l)));
    lab.write("after", 1);
    let left = format!("{left}\n{}", lab.sums());
    lab.close();
    normal_one_disk(&lab, &a, &left, &mut lab.guard());
}

/// The new disk of a replacement dies too, and the person goes on with the
/// good one alone: both others go.
#[test]
#[ignore = "needs root, btrfs and loop devices; see the top of the file"]
fn a_replacement_that_fails_ends_on_one_disk() {
    let lab = Lab::new("afail");
    let (a, b, id, _) = mirror(&lab, 35);
    lab.detach(&b);
    let new = lab.make_disk("c.img", 2 * GIB);
    let r = &mut lab.guard();
    let how = pool::open_replacing(&a, Some(&new), None, &id, &lab.mnt, r).unwrap();
    assert_eq!(how, Opened::Full);
    lab.write("on-both", 40);
    let ours = [a.clone(), new.clone()];
    std::thread::scope(|s| {
        let p = s.spawn(|| copy_replace(&lab, &ours));
        std::thread::sleep(Duration::from_millis(300));
        sh_may("btrfs", &["balance", "pause", &lab.mnt]);
        let _ = p.join().unwrap();
    });
    let sums = lab.sums();
    lab.close();
    lab.detach(&new);

    pool::open_without(&a, None, &lab.mnt, r).unwrap();
    lab.check(&sums, "opened alone");
    let list = grow::devices(&lab.mnt, r).unwrap();
    assert_eq!(grow::strays(&list, &ours[..1]).len(), 2, "{list:?}");
    grow::forget_balance(&lab.mnt, r).unwrap();
    assert!(alone_to_the_end(&lab, &a));
    lab.close();
    normal_one_disk(&lab, &a, &sums, r);
}

/// The encrypted kind, and the disk that is left is still open under its old
/// name: the second one of the record, now the first.
#[test]
#[ignore = "needs root, btrfs, loop devices and dm-crypt; see the top of the file"]
fn an_encrypted_mirror_goes_on_with_one_disk() {
    let mut lab = Lab::new("acrypt");
    assert!((0..pool::MAPPINGS).all(|i| !Path::new(&mapping(i)).exists()));
    lab.crypt = true;
    let lab = lab;
    let key = alp_crypto::keys::PoolKey::generate().unwrap();
    let (a, b) = (lab.make_disk("a.img", HARD), lab.make_disk("b.img", HARD));
    let r = &mut lab.guard();
    let mut two = plan();
    two.members.push(PoolMember::ExistingPartition {
        disk: DiskId("b".into()),
        partition_uuid: "b".into(),
    });
    (two.data_profile, two.metadata_profile) = (RaidProfile::Raid1, RaidProfile::Raid1);
    pool::create(&two, &[a.clone(), b.clone()], &key, &lab.mnt, r).unwrap();
    for i in 0..8 {
        lab.write(&format!("f{i}"), 40);
    }
    let close = || pool::close(pool::MAPPINGS, &lab.mnt, &mut lab.guard()).unwrap();
    close();
    let old_sum = || sh("sha256sum", &[&lab.disk("a.img").to_string_lossy()]);
    let old_was = old_sum();
    sh_key(&lab, &b, &key);
    assert!(Path::new(&mapping(1)).exists());

    pool::open_without(&b, Some(&key), &lab.mnt, r).unwrap();
    assert!(!Path::new(&mapping(1)).exists());
    lab.write("during", 40);
    let sums = lab.sums();
    assert!(alone_to_the_end(&lab, &mapping(0)));
    close();
    let one = [(b.clone(), true)];
    assert_eq!(
        pool::open(&one, 0, &key, &lab.mnt, r).unwrap(),
        Opened::Full
    );
    assert!(!is_mounted_with(&lab).contains("degraded"));
    lab.check(&sums, "one normal disk");
    assert!(lab.kept().single());
    close();
    assert_eq!(old_sum(), old_was, "the old disk was written to");
}

/// Almost full: nothing is begun that could run out of room, the archive
/// stays writable, and it goes on once something is deleted.
#[test]
#[ignore = "needs root, btrfs and loop devices; see the top of the file"]
fn an_almost_full_archive_waits_for_room_and_is_replaced() {
    let lab = Lab::new("full");
    let (a, _b, id, _) = mirror(&lab, 60);
    let new = lab.make_disk("c.img", HARD);
    let ours = [a.clone(), new.clone()];
    let open =
        || pool::open_replacing(&a, Some(&new), None, &id, &lab.mnt, &mut lab.guard()).unwrap();
    assert_eq!(open(), Opened::Full);
    let n = lab.fill();
    let sums = lab.sums();
    let mut waited = 0;
    for i in 0..n {
        assert_eq!(grow::next(replace_facts(&lab, &ours)), Step::Start);
        match copy_replace(&lab, &ours) {
            Ok(done) => {
                assert!(done);
                break;
            }
            Err(e) => assert!(e.contains("No space left"), "{e}"),
        }
        waited += 1;
        let how = sh("findmnt", &["-no", "OPTIONS", &lab.mnt]);
        assert!(how.starts_with("rw"), "{how}");
        let _ = fs::remove_file(format!("{}/@archive/fill{i}", lab.mnt));
        sh("btrfs", &["filesystem", "sync", &lab.mnt]);
    }
    assert!(waited > 0, "it was never full");
    eprintln!("{n} files filled it, {waited} deleted before it went on");
    let left = lab.sums();
    assert!(left.lines().all(|l| sums.contains(l)));
    replace_to_the_end(&lab, &ours);
    lab.close();
    whole(&lab, &ours, &left);
}

/// Power cuts at a dozen moments, from the joining to the last step.
#[test]
#[ignore = "needs root, btrfs and loop devices; see the top of the file"]
fn a_power_cut_while_a_disk_is_replaced_loses_nothing() {
    let lab = Lab::new("rcut");
    let (a, b, id, sums) = mirror(&lab, 35);
    let new = lab.make_disk("c.img", 2 * GIB);
    lab.detach(&b);
    let ours = [a.clone(), new.clone()];
    let cut = |n: usize| lab.cut(&format!("cut{n}"));
    let mut cuts = 0;
    std::thread::scope(|s| {
        let work = s.spawn(|| {
            let r = &mut lab.guard();
            let how = pool::open_replacing(&a, Some(&new), None, &id, &lab.mnt, r).unwrap();
            assert_eq!(how, Opened::Full);
            replace_to_the_end(&lab, &ours);
        });
        while !work.is_finished() && cuts < 40 {
            cut(cuts);
            cuts += 1;
            std::thread::sleep(Duration::from_millis(40));
        }
        work.join().unwrap();
    });
    cut(cuts);
    cuts += 1;
    lab.close();
    ours.iter().for_each(|d| lab.detach(d));

    let r = &mut lab.guard();
    let mut seen = std::collections::BTreeMap::new();
    for n in 0..cuts {
        let at = lab.outer.join(format!("cut{n}"));
        let a = lab.attach(&at.join("a.img"));
        // The good disk alone has everything at any moment.
        let how = pool::open_replacing(&a, None, None, &id, &lab.mnt, r).unwrap();
        lab.check(&sums, &format!("cut {n}, the good disk alone, {how:?}"));
        lab.close();
        let c = lab.attach(&at.join("c.img"));
        let ours = [a.clone(), c.clone()];
        let how = pool::open_replacing(&a, Some(&c), None, &id, &lab.mnt, r).unwrap();
        assert_eq!(how, Opened::Full, "cut {n}");
        lab.check(&sums, &format!("cut {n}, both disks"));
        let step = grow::next(replace_facts(&lab, &ours));
        *seen.entry(format!("{step:?}")).or_insert(0) += 1;
        replace_to_the_end(&lab, &ours);
        lab.close();
        whole(&lab, &ours, &sums);
        ours.iter().for_each(|d| lab.detach(d));
        sh(
            "btrfs",
            &["subvolume", "delete", "-c", &at.to_string_lossy()],
        );
    }
    eprintln!("{cuts} cuts, next steps seen: {seen:?}");
}

/// The new disk stops taking writes half way (its file is on a file system
/// that is full), is pulled out, and a third disk takes its place.
#[test]
#[ignore = "needs root, btrfs and loop devices; see the top of the file"]
fn a_new_disk_that_dies_half_way_takes_nothing_with_it() {
    let lab = Lab::new("dies");
    let (a, b, id, sums) = mirror(&lab, 60);
    let r = &mut lab.guard();
    lab.detach(&a);
    let small = lab.attach(&lab.file("small.img", 400 << 20));
    lab.own(&small);
    sh("mkfs.btrfs", &["-q", "-m", "single", &small]);
    let place = lab.outer.join("small");
    fs::create_dir(&place).unwrap();
    sh("mount", &["-t", "btrfs", &small, &place.to_string_lossy()]);
    let file = place.join("c.img");
    fs::File::create_new(&file).unwrap().set_len(HARD).unwrap();
    let new = lab.attach(&file);

    let how = pool::open_replacing(&b, Some(&new), None, &id, &lab.mnt, r).unwrap();
    assert_eq!(how, Opened::Full);
    let ours = [b.clone(), new.clone()];
    let end = copy_replace(&lab, &ours);
    eprintln!("the new disk died: {end:?}");
    assert_eq!(grow::any_error(&lab.mnt, &ours, r), Some(true));
    assert!(grow::errors(&lab.mnt, &new, r).unwrap() > 0);
    lab.check(&sums, "after the new disk died");
    lab.close();
    lab.detach(&new);
    sh("umount", &[&place.to_string_lossy()]);
    lab.detach(&small);

    // Without it: only to look, and everything is there.
    let how = pool::open_replacing(&b, None, None, &id, &lab.mnt, r).unwrap();
    assert!(matches!(how, Opened::Degraded { .. }), "{how:?}");
    lab.check(&sums, "without the dead disk");
    let list = grow::usage(&lab.mnt, r).unwrap();
    assert_eq!(grow::strays(&list, &ours[..1]).len(), 2, "{list:?}");
    lab.close();
    let third = lab.make_disk("d.img", 2 * GIB);
    let ours = [b.clone(), third.clone()];
    let how = pool::open_replacing(&b, Some(&third), None, &id, &lab.mnt, r).unwrap();
    assert_eq!(how, Opened::Full);
    replace_to_the_end(&lab, &ours);
    lab.close();
    whole(&lab, &ours, &sums);
}

/// A file on the good disk is damaged: it is told, everything else gets its
/// second copy, and once that file is deleted the replacement ends.
#[test]
#[ignore = "needs root, btrfs and loop devices; see the top of the file"]
fn damage_on_the_good_disk_keeps_the_rest_moving() {
    let lab = Lab::new("damage");
    let (a, b, id, sums) = mirror(&lab, 60);
    let r = &mut lab.guard();
    lab.detach(&b);
    // Some bytes of f3 on the disk, found by what is in them.
    let gone = ("/dev/loop-gone".to_string(), false);
    pool::open_plain(&[(a.clone(), true), gone], 1, &lab.mnt, r).unwrap();
    let mut want = vec![0u8; 4096];
    {
        use std::io::Read;
        let mut f = fs::File::open(format!("{}/@archive/f3", lab.mnt)).unwrap();
        f.read_exact(&mut want).unwrap();
    }
    lab.close();
    {
        use std::io::{Read, Seek, SeekFrom, Write};
        let mut f = fs::File::options()
            .read(true)
            .write(true)
            .open(lab.disk("a.img"))
            .unwrap();
        let (mut at, mut buf) = (0u64, vec![0u8; 1 << 20]);
        // Also where it was before the second disk joined.
        let mut found = Vec::new();
        loop {
            let n = f.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            let here = buf[..n].chunks(4096).enumerate();
            found.extend(
                here.filter(|(_, c)| *c == want)
                    .map(|(i, _)| at + i as u64 * 4096),
            );
            at += n as u64;
        }
        assert!(!found.is_empty(), "f3 was not found on the disk");
        for at in found {
            f.seek(SeekFrom::Start(at)).unwrap();
            f.write_all(&[7u8; 4096]).unwrap();
        }
        f.sync_all().unwrap();
    }
    lab.detach(&a);
    let a = lab.attach(&lab.disk("a.img"));
    let new = lab.make_disk("c.img", HARD);
    let ours = [a.clone(), new.clone()];
    let how = pool::open_replacing(&a, Some(&new), None, &id, &lab.mnt, r).unwrap();
    assert_eq!(how, Opened::Full);
    let before = replace_facts(&lab, &ours).leaving.unwrap();
    let e = copy_replace(&lab, &ours).unwrap_err();
    assert!(e.contains("Input/output error"), "{e}");
    let left = replace_facts(&lab, &ours).leaving.unwrap();
    assert!(left > 0 && left < before / 2, "{before} {left}");
    assert_eq!(grow::next(replace_facts(&lab, &ours)), Step::Start);
    let rest: Vec<&str> = sums.lines().filter(|l| !l.ends_with("/f3")).collect();
    let rest = rest.join("\n");
    lab.check(&rest, "beside the damaged file");
    fs::remove_file(format!("{}/@archive/f3", lab.mnt)).unwrap();
    sh("btrfs", &["filesystem", "sync", &lab.mnt]);
    replace_to_the_end(&lab, &ours);
    // What was counted meanwhile asks for a check of both disks.
    assert_eq!(grow::any_error(&lab.mnt, &ours, r), Some(true));
    grow::clear_errors(&lab.mnt, r).unwrap();
    lab.close();
    whole(&lab, &ours, &rest);
}

/// The encrypted kind. The broken disk is still open under a name of the
/// pool's when the replacement begins; the new one is locked under another.
#[test]
#[ignore = "needs root, btrfs, loop devices and dm-crypt; see the top of the file"]
fn a_broken_disk_of_an_encrypted_mirror_is_replaced() {
    use alp_crypto::keys::PoolKey;
    let mut lab = Lab::new("rcrypt");
    assert!((0..pool::MAPPINGS).all(|i| !Path::new(&mapping(i)).exists()));
    lab.crypt = true;
    let lab = lab;
    let (key, words) = (PoolKey::generate().unwrap(), "one two three four");
    let a = lab.make_disk("a.img", HARD);
    let b = lab.make_disk("b.img", HARD);
    let r = &mut lab.guard();
    let mut two = plan();
    two.members.push(PoolMember::ExistingPartition {
        disk: DiskId("b".into()),
        partition_uuid: "b".into(),
    });
    (two.data_profile, two.metadata_profile) = (RaidProfile::Raid1, RaidProfile::Raid1);
    let id = pool::create(&two, &[a.clone(), b.clone()], &key, &lab.mnt, r).unwrap();
    for i in 0..8 {
        lab.write(&format!("f{i}"), 40);
    }
    let sums = lab.sums();
    let close = || pool::close(pool::MAPPINGS, &lab.mnt, &mut lab.guard()).unwrap();
    close();

    // Disk a is broken: b has everything, and is number 1 in the record.
    let gone = [("/dev/loop-gone".to_string(), false), (b.clone(), true)];
    pool::open(&gone, 1, &key, &lab.mnt, r).unwrap();
    let new = lab.make_disk("c.img", 2 * GIB);
    assert_eq!(grow::lock_member(&new, 2, &key, r).unwrap(), mapping(2));
    pool::add_password(r, &new, &key, "a password", 3).unwrap();
    pool::add_recovery(r, &new, &key, words, 1).unwrap();
    close();
    // As a close that did not work leaves it: the old disk under the new
    // one's name.
    sh_key(&lab, &a, &key);
    assert!(Path::new(&mapping(1)).exists());
    let old_was = sh("sha256sum", &[&lab.disk("a.img").to_string_lossy()]);

    let ours = [mapping(0), mapping(1)];
    let open = |new: Option<&str>| {
        pool::open_replacing(&b, new, Some(&key), &id.0, &lab.mnt, &mut lab.guard()).unwrap()
    };
    assert_eq!(open(Some(&new)), Opened::Full);
    let on = sh("cryptsetup", &["status", &mapping(1)]);
    assert!(on.contains(&new), "{on}");
    lab.write("during", 20);
    let sums = format!("{sums}\n{}", lab.sums());
    close();
    // The new one is away, or its lock is gone: only to look.
    assert!(matches!(open(None), Opened::Degraded { .. }));
    lab.check(&sums, "without the new disk");
    close();
    assert_eq!(open(Some(&new)), Opened::Full);
    replace_to_the_end(&lab, &ours);
    lab.check(&sums, "replaced");
    close();
    let both = [(b.clone(), true), (new.clone(), true)];
    assert_eq!(
        pool::open(&both, 1, &key, &lab.mnt, r).unwrap(),
        Opened::Full
    );
    sh("btrfs", &["scrub", "start", "-B", &lab.mnt]);
    assert_eq!(grow::any_error(&lab.mnt, &ours, r), Some(false));
    close();
    let alone = [("/dev/loop-gone".to_string(), false), (new.clone(), true)];
    pool::open(&alone, 1, &key, &lab.mnt, r).unwrap();
    lab.check(&sums, "from the new disk alone");
    close();
    assert!(pool::test_password(r, &new, "a password", 3).unwrap());
    assert!(pool::test_recovery(r, &new, words, 1).unwrap());
    let old_is = sh("sha256sum", &[&lab.disk("a.img").to_string_lossy()]);
    assert_eq!(old_is, old_was, "the old disk was written to");
}

/// Open `dev` as mapping 1, as `pool` does.
fn sh_key(lab: &Lab, dev: &str, key: &alp_crypto::keys::PoolKey) {
    let gone = ("/dev/loop-gone".to_string(), false);
    let r = &mut lab.guard();
    pool::open(&[gone, (dev.to_string(), true)], 1, key, &lab.mnt, r).unwrap();
    sh("umount", &[&lab.mnt]);
}

/// The disk that has everything stops taking writes for a while (its file is
/// on a file system with a limit), and files are saved meanwhile: only the
/// new disk has them. Repaired as `alp-pool-check@` does it while files are
/// copied, stopped half way and gone on with, it alone has every file again;
/// without the repair it does not (`alp_live::repair`), but it can go on
/// alone with everything from before (`alp_live::diskadd::lose`).
#[test]
#[ignore = "needs root, btrfs and loop devices; see the top of the file"]
fn the_good_disk_misses_files_and_gets_them_back() {
    for way in [Way::Both, Way::Replace] {
        let lab = Lab::new(if way == Way::Both {
            "behind"
        } else {
            "rbehind"
        });
        let r = &mut lab.guard();
        let (a, id) = if way == Way::Both {
            let (a, _) = one_disk(&lab, 30);
            lab.close();
            (a, String::new())
        } else {
            let (a, b, id, _) = mirror(&lab, 30);
            lab.detach(&b);
            (a, id)
        };
        lab.detach(&a);
        let small = lab.attach(&lab.file("small.img", 1800 << 20));
        lab.own(&small);
        sh("mkfs.btrfs", &["-q", &small]);
        let place = lab.outer.join("small");
        fs::create_dir(&place).unwrap();
        let place = &*place.to_string_lossy();
        sh("mount", &["-t", "btrfs", &small, place]);
        let (from, file) = (lab.disk("a.img"), format!("{place}/a.img"));
        sh("cp", &["--sparse=always", &from.to_string_lossy(), &file]);
        let a = lab.attach(Path::new(&file));
        let new = lab.make_disk("c.img", HARD);
        let open = |a: &str, new: Option<&str>| {
            let r = &mut lab.guard();
            if way == Way::Both {
                pool::open_joining(a, new, None, &lab.mnt, r)
            } else {
                pool::open_replacing(a, new, None, &id, &lab.mnt, r)
            }
        };
        assert_eq!(open(&a, Some(&new)).unwrap(), Opened::Full);
        if way == Way::Both {
            grow::add(&lab.mnt, &new, r).unwrap();
            to_the_end(&lab, way);
        } else {
            // What btrfs keeps about the files was moved, and the places with
            // room: every new file goes to the new disk too.
            let list = grow::usage(&lab.mnt, r).unwrap();
            let lost = grow::strays(&list, &[a.clone(), new.clone()])[0].id;
            let what = format!("-mdevid={lost}");
            sh(
                "btrfs",
                &["balance", "start", &what, "-dusage=95", &lab.mnt],
            );
        }
        grow::clear_errors(&lab.mnt, r).unwrap();
        sh("btrfs", &["filesystem", "sync", &lab.mnt]);
        let before = lab.sums();

        // A limit far below what is there: every write is refused. A file
        // system filled to the end still took some (kernel 6.12).
        sh("btrfs", &["quota", "enable", place]);
        sh("btrfs", &["qgroup", "limit", "4K", place]);
        for i in 0..20 {
            lab.write(&format!("while-away{i}"), 4);
        }
        sh("btrfs", &["filesystem", "sync", &lab.mnt]);
        // What `repair::look` sees, and nothing on the new disk.
        let missed = grow::errors(&lab.mnt, &a, r).unwrap();
        assert!(missed > 0, "{way:?}: it took everything");
        assert_eq!(grow::errors(&lab.mnt, &new, r), Some(0));
        let sums = lab.sums();
        lab.close();
        sh("btrfs", &["quota", "disable", place]);
        lab.detach(&new);

        // The first disk as it is now, alone: the last files are not there.
        let copy = lab.disk("copy.img");
        lab.detach(&a);
        sh("cp", &["--sparse=always", &file, &copy.to_string_lossy()]);
        let c = lab.attach(&copy);
        let how = open(&c, None);
        let whole = how.is_ok() && {
            fs::write("/proc/sys/vm/drop_caches", "3").unwrap();
            lab.sums_or("true") == sums
        };
        eprintln!("{way:?}: {missed} errors; alone, not repaired: {how:?}");
        assert!(!whole, "{way:?}: nothing was missing");
        sh_may("umount", &[&lab.mnt]);
        // The new disk never comes back, and the person gives those files up:
        // everything from before is there, and it ends as a normal archive.
        // (A disk that took the superblock and not what that names does not
        // open at all: ADR 0068, not made here.)
        pool::open_without(&c, None, &lab.mnt, r).unwrap();
        lab.write("after", 4);
        let kept = lab.sums();
        lab.check(&before, "given up only what the new disk had");
        assert!(alone_to_the_end(&lab, &c));
        lab.close();
        normal_one_disk(&lab, &c, &kept, r);
        lab.close();
        lab.detach(&c);
        fs::remove_file(&copy).unwrap();

        let a = lab.attach(Path::new(&file));
        let new = lab.attach(&lab.disk("c.img"));
        assert_eq!(open(&a, Some(&new)).unwrap(), Opened::Full);
        let run_scrub = |how: &str| {
            lab.own(&a);
            let args = ["scrub", how, "-B", "-c", "3", &a];
            Command::new("btrfs").args(args).spawn().unwrap()
        };
        let mut p = run_scrub("start");
        std::thread::sleep(Duration::from_millis(100));
        sh_may("btrfs", &["scrub", "cancel", &lab.mnt]);
        p.wait().unwrap();
        let status = || scrub::status(&lab.mnt, &mut lab.guard()).unwrap();
        // Stopped, but btrfs may say "finished".
        let stopped = status();
        assert!(stopped.doubtful, "{stopped:?}");
        let how = match stopped.or_again(false).phase {
            Phase::Stopped => "resume",
            Phase::Never => "start",
            _ => panic!("{stopped:?}"),
        };
        eprintln!("{way:?}: stopped, {how} next: {stopped:?}");
        assert!(run_scrub(how).wait().unwrap().success());
        let end = status();
        assert_eq!((end.phase, end.lost), (Phase::Finished, 0), "{end:?}");
        lab.close();
        lab.detach(&new);

        if way == Way::Both {
            // The way back to one disk.
            pool::open_without(&a, None, &lab.mnt, r).unwrap();
        } else {
            open(&a, None).unwrap();
        }
        lab.check(&sums, "the first disk alone, repaired");
        lab.close();
        lab.detach(&a);
        sh("umount", &[place]);
    }
}
