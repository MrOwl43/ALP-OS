// SPDX-License-Identifier: AGPL-3.0-or-later
//! Adding a disk and going back (ADR 0058) on a real btrfs, with two files
//! as pretend disks. Not part of the normal test run: it needs root and a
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
        sh(
            "sh",
            &[
                "-c",
                &format!(
                    "cd {}/@archive && find . -type f -exec sha256sum {{}} +",
                    self.mnt
                ),
            ],
        )
    }

    /// Every file of `want` still reads back the same.
    fn check(&self, want: &str, when: &str) {
        // Read from the disks, not from memory.
        fs::write("/proc/sys/vm/drop_caches", "3").unwrap();
        let have = self.sums();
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

    fn close(&self) {
        pool::close(0, &self.mnt, &mut self.guard()).unwrap();
    }

    /// `btrfs balance` as the unit runs it.
    fn balance(&self, what: &str, way: Way) -> std::process::Child {
        let args = if what == "resume" {
            vec!["balance".into(), "resume".into(), self.mnt.clone()]
        } else {
            grow::start_args(way, false, &self.mnt)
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
        if self.crypt {
            for i in 0..2 {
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
            match a.strip_prefix("/dev/mapper/") {
                Some(_) => {
                    assert!(self.lab.crypt && [mapping(0), mapping(1)].contains(a));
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
            "mkdir",
            "mkfs.btrfs",
            "mount",
            "mountpoint",
            "sleep",
            "test",
            "umount",
            "wipefs",
        ];
        assert!(known.contains(&program), "{program} is not known here");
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
            Step::Start => assert!(lab.balance("start", way).wait().unwrap().success()),
            Step::Resume => assert!(lab.balance("resume", way).wait().unwrap().success()),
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
    let mut p = lab.balance("resume", Way::Both);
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
    let mut p = lab.balance("start", Way::Both);
    std::thread::sleep(Duration::from_millis(300));
    r.run(
        "btrfs",
        &["balance".into(), "pause".into(), lab.mnt.clone()],
        None,
    );
    p.wait().unwrap();
    lab.write("late", 40);
    let sums = format!("{sums}\n{}", lab.sums());
    lab.close();

    // The new disk is still connected and must not join by itself.
    pool::open_without(&a, Some(&b), None, &lab.mnt, r).unwrap();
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
    let cut = |n: usize| {
        sh(
            "btrfs",
            &[
                "subvolume",
                "snapshot",
                &lab.outer.join("disks").to_string_lossy(),
                &lab.outer.join(format!("cut{n}")).to_string_lossy(),
            ],
        );
    };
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
    let mut p = lab.balance("start", Way::Both);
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
