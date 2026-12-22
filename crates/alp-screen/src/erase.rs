// SPDX-License-Identifier: AGPL-3.0-or-later
//! The one delete confirmation of the first setup (UX review 2026-12-22,
//! approved by the owner that day; it replaces the three delete screens
//! per disk of demo 0.27). Every question is asked first; then, after
//! "Ready to set up", one page names every disk that will be erased with
//! what is on it now, names every disk that stays as it is, and asks for
//! one tick and one slide. Nothing is sent to alpd before that.
//!
//! This module is the logic only, so the promises are tested here:
//!
//! - A pick that erases anything needs a [`Confirm`] ([`may_start`]).
//! - A confirmation counts only for the very disks it showed (name, model,
//!   exact size, contents, a system to delete): another pick, or another
//!   answer that changes what is erased, needs a new one.
//! - The page is drawn from a fresh disk list; a disk that is gone, was
//!   swapped or holds something else than when it was picked is never
//!   shown as confirmed ([`Listing::new`] refuses).
//!
//! alpd and the installer check again on their own: the plan's token, the
//! exact disk list and a fresh look at every disk before writing
//! (`ALP-INST-401`), and Windows or macOS only on the disk named in
//! `delete_os`.

use serde_json::Value;

use crate::home_view::Line;
use crate::model::install::{Disk, plain_contents};
use crate::model::place::Erasable;

/// A disk the answers given so far would erase.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    /// The disk with what was on it when it was picked (from the plan for
    /// a disk with Windows or macOS).
    pub disk: Erasable,
    /// Deleting the Windows or macOS on it is part of the pick
    /// (`delete_os`).
    pub delete_os: bool,
}

impl Target {
    /// The disks of a pick; `delete_os` names the one whose Windows or
    /// macOS is part of it.
    pub fn list(disks: &[Erasable], delete_os: Option<&str>) -> Vec<Target> {
        disks
            .iter()
            .map(|d| Target {
                disk: d.clone(),
                delete_os: delete_os == Some(d.disk.as_str()),
            })
            .collect()
    }

    /// Something other than an empty disk is deleted.
    pub fn loses(&self) -> bool {
        self.delete_os || self.disk.holds_files()
    }
}

/// Whether alpd's offer for a red button may be followed: its `confirm`
/// list must end with the final confirmation and name only screens this
/// version knows (fail closed: an unknown guard is not skipped).
pub fn offer_ok(action: &Value) -> bool {
    match action["do"].as_str() {
        Some("delete" | "destroy") => {}
        _ => return true,
    }
    action["confirm"].as_array().is_some_and(|a| {
        a.last().and_then(Value::as_str) == Some("last_chance")
            && a.iter().all(|c| {
                matches!(
                    c.as_str(),
                    Some("live_stick_only" | "popup" | "stop" | "last_chance")
                )
            })
    })
}

/// One disk on the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Kernel name.
    pub disk: String,
    /// The disk's name as the person knows it, with its kernel name when
    /// two connected disks look the same.
    pub title: String,
    pub size: String,
    /// What is deleted, or why it stays.
    pub what: Line,
}

/// What the page shows: the disks erased, and every other connected disk.
#[derive(Debug, Clone, PartialEq)]
pub struct Listing {
    pub targets: Vec<Target>,
    pub erased: Vec<Row>,
    pub kept: Vec<Row>,
}

/// Why the page cannot be shown: this disk is not what it was when it was
/// picked, so it is asked again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed(pub String);

fn key(key: &'static str) -> Line {
    Line {
        key,
        values: Vec::new(),
        words: None,
    }
}

fn with(k: &'static str, name: &'static str, v: String) -> Line {
    Line {
        values: vec![(name, v)],
        ..key(k)
    }
}

/// "Windows" or "macOS" on this disk, as alpd's disk rules say.
pub(crate) fn desktop_os(d: &Disk) -> Option<&'static str> {
    let of = |v: &Value| match v.as_str() {
        Some("windows" | "holds_windows") => Some("Windows"),
        Some("macos" | "holds_macos") => Some("macOS"),
        _ => None,
    };
    d.offers.as_object()?.values().find_map(|o| {
        of(&o["caution"]).or_else(|| of(&o["why"])).or_else(|| {
            o["actions"]
                .as_array()
                .and_then(|a| a.iter().find_map(|x| of(&x["loss"])))
        })
    })
}

fn is_start_stick(d: &Disk) -> bool {
    d.offers
        .as_object()
        .is_some_and(|p| p.values().any(|o| o["why"] == "start_stick"))
}

/// The names people gave the parts of a disk (`ntfs "Photos" (4 TB)`).
fn labels(contents: &[String]) -> Vec<String> {
    contents
        .iter()
        .filter_map(|c| c.split('"').nth(1))
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// What is deleted with this disk, in plain words.
fn what(t: &Target, os: Option<&'static str>) -> Line {
    if t.delete_os {
        return match os {
            Some(os) => with("erase.what.os", "os", os.to_string()),
            None => key("erase.what.system"),
        };
    }
    match plain_contents(&t.disk.contents).0 {
        "empty" => key("erase.what.empty"),
        "windows" => with("erase.what.os", "os", "Windows".into()),
        "bitlocker" => key("erase.what.locked"),
        "alp_install" => key("erase.what.unfinished"),
        _ => {
            let l = labels(&t.disk.contents);
            if l.is_empty() {
                key("erase.what.files")
            } else {
                with("erase.what.files_named", "names", l.join(", "))
            }
        }
    }
}

impl Listing {
    /// The page for `targets` from a disk list read just now. `reopen`:
    /// old archives opened again (never erased). Refused when a disk to
    /// erase is not there any more, is another disk under the same name,
    /// or holds something else now.
    pub fn new(targets: &[Target], reopen: &[String], fresh: &[Disk]) -> Result<Self, Changed> {
        let mut erased = Vec::new();
        for (i, t) in targets.iter().enumerate() {
            let e = &t.disk;
            let changed = || Changed(e.disk.clone());
            if targets[..i].iter().any(|o| o.disk.disk == e.disk) || reopen.contains(&e.disk) {
                return Err(changed());
            }
            let d = fresh
                .iter()
                .find(|d| d.name == e.disk)
                .ok_or_else(changed)?;
            let same = d.size_bytes > 0
                && d.size_bytes == e.size_bytes
                && d.model == e.model
                && !d.reopenable
                && !is_start_stick(d);
            // The list names no contents for a disk it does not offer (one
            // with Windows or macOS); that disk must still hold a system.
            // Every other disk must still hold what was picked.
            let held = if t.delete_os {
                desktop_os(d).is_some()
            } else {
                d.contents == e.contents
            };
            if !same || !held {
                return Err(changed());
            }
            erased.push(Row {
                disk: d.name.clone(),
                title: title(d, fresh),
                size: d.size.clone(),
                what: what(t, desktop_os(d)),
            });
        }
        let kept = fresh
            .iter()
            .filter(|d| !targets.iter().any(|t| t.disk.disk == d.name))
            .map(|d| Row {
                disk: d.name.clone(),
                title: title(d, fresh),
                size: d.size.clone(),
                what: key(if is_start_stick(d) {
                    "erase.kept.stick"
                } else if reopen.contains(&d.name) {
                    "erase.kept.archive"
                } else {
                    "erase.kept.same"
                }),
            })
            .collect();
        Ok(Listing {
            targets: targets.to_vec(),
            erased,
            kept,
        })
    }

    /// Something other than empty disks is deleted: the tick is needed.
    pub fn loses_something(&self) -> bool {
        self.targets.iter().any(Target::loses)
    }
}

/// A disk's name for the person; the kernel name too when another disk
/// has the same name and size.
fn title(d: &Disk, all: &[Disk]) -> String {
    if d.model.is_empty() {
        return d.name.clone();
    }
    let twin = all
        .iter()
        .any(|o| o.name != d.name && o.model == d.model && o.size == d.size);
    if twin {
        format!("{} ({})", d.model, d.name)
    } else {
        d.model.clone()
    }
}

/// The person's answer on the page. Made new each time the page opens.
#[derive(Debug, Clone, PartialEq)]
pub struct Confirm {
    pub list: Listing,
    has_copy: bool,
    done: bool,
}

impl Confirm {
    pub fn new(list: Listing) -> Self {
        Confirm {
            list,
            has_copy: false,
            done: false,
        }
    }

    /// "I have a copy of everything I need". Taking the tick away also
    /// takes the confirmation away.
    pub fn tick(&mut self, on: bool) {
        self.has_copy = on;
        self.done = false;
    }

    pub fn can_slide(&self) -> bool {
        self.has_copy || !self.list.loses_something()
    }

    /// The slide reached its end. True once it counts.
    pub fn slid(&mut self) -> bool {
        self.done = self.can_slide();
        self.done
    }

    /// Confirmed, for exactly these disks.
    pub fn allows(&self, targets: &[Target]) -> bool {
        self.done && self.can_slide() && self.list.targets == targets
    }
}

/// May the answers be sent now? Yes when they erase nothing, or when the
/// page was confirmed for exactly what they erase.
pub fn may_start(targets: &[Target], confirm: Option<&Confirm>) -> bool {
    targets.is_empty() || confirm.is_some_and(|c| c.allows(targets))
}

/// The door between the answers and the first call that writes anything
/// (setup.rs keeps one, and asks it right before `password/setup` and
/// `install/start`). It opens once per confirmation, for exactly the
/// disks shown, and every way off the page shuts it.
#[derive(Debug, Default)]
pub struct Gate {
    confirm: Option<Confirm>,
    /// Counts the page's disk reads: only the newest answer is shown.
    asked: u32,
}

impl Gate {
    /// The page opens: an earlier confirmation is gone; the number to give
    /// back with the disk list.
    pub fn ask(&mut self) -> u32 {
        self.shut();
        self.asked
    }

    /// The disk list for request `n` came. `false`: an old answer.
    pub fn is_current(&self, n: u32) -> bool {
        n == self.asked
    }

    /// The page names these disks now (nothing confirmed yet).
    pub fn show(&mut self, list: Listing) {
        self.confirm = Some(Confirm::new(list));
    }

    /// Back, Cancel, another page or another answer: nothing is confirmed,
    /// and a disk list still on its way is not shown either.
    pub fn shut(&mut self) {
        self.confirm = None;
        self.asked = self.asked.wrapping_add(1);
    }

    pub fn tick(&mut self, on: bool) -> bool {
        match &mut self.confirm {
            Some(c) => {
                c.tick(on);
                c.can_slide()
            }
            None => false,
        }
    }

    pub fn slid(&mut self) -> bool {
        self.confirm.as_mut().is_some_and(Confirm::slid)
    }

    /// May these answers be sent? A confirmation counts once: asking uses
    /// it up, also when the answer is no.
    pub fn pass(&mut self, targets: &[Target]) -> bool {
        let ok = may_start(targets, self.confirm.as_ref());
        self.shut();
        ok
    }
}

/// Every text key this module names (checked against en.json).
pub const KEYS: &[&str] = &[
    "erase.what.os",
    "erase.what.system",
    "erase.what.empty",
    "erase.what.locked",
    "erase.what.unfinished",
    "erase.what.files",
    "erase.what.files_named",
    "erase.kept.stick",
    "erase.kept.archive",
    "erase.kept.same",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk_cards::sample;
    use crate::i18n::Texts;
    use serde_json::json;

    fn texts() -> Texts {
        Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap()
    }

    /// The sample computer with exact sizes: Windows inside (nvme0n1), an
    /// empty hard disk (sda), one with files (sdb), the start stick (sdc)
    /// and an old archive (sdd).
    fn disks() -> Vec<Disk> {
        let mut l = sample();
        for (i, d) in l.iter_mut().enumerate() {
            d.size_bytes = 1_000_000 + i as u64;
        }
        l
    }

    fn target(l: &[Disk], name: &str, delete_os: bool) -> Target {
        let d = l.iter().find(|d| d.name == name).unwrap();
        Target {
            disk: Erasable {
                disk: d.name.clone(),
                contents: if delete_os {
                    vec!["ntfs \"Windows\" (511 GB)".into()]
                } else {
                    d.contents.clone()
                },
                model: d.model.clone(),
                size_bytes: d.size_bytes,
            },
            delete_os,
        }
    }

    fn confirmed(l: Listing) -> Confirm {
        let mut c = Confirm::new(l);
        c.tick(true);
        assert!(c.slid());
        c
    }

    #[test]
    fn nothing_starts_without_the_confirmation() {
        let l = disks();
        let t = vec![target(&l, "nvme0n1", true), target(&l, "sdb", false)];
        assert!(!may_start(&t, None), "page never shown");
        let mut c = Confirm::new(Listing::new(&t, &[], &l).unwrap());
        assert!(!may_start(&t, Some(&c)), "shown, not answered");
        // The slide alone does not count: the tick comes first.
        assert!(!c.can_slide());
        assert!(!c.slid());
        assert!(!may_start(&t, Some(&c)));
        c.tick(true);
        assert!(!may_start(&t, Some(&c)), "tick alone");
        assert!(c.slid());
        assert!(may_start(&t, Some(&c)));
        // Taking the tick away takes the confirmation away.
        c.tick(false);
        assert!(!may_start(&t, Some(&c)));
        c.tick(true);
        assert!(!may_start(&t, Some(&c)), "the slide is asked again");
    }

    #[test]
    fn answers_that_erase_nothing_need_no_page() {
        assert!(may_start(&[], None));
    }

    #[test]
    fn an_empty_disk_is_named_too_and_needs_the_slide_only() {
        let l = disks();
        let t = vec![target(&l, "sda", false)];
        assert!(!may_start(&t, None));
        let list = Listing::new(&t, &[], &l).unwrap();
        assert!(!list.loses_something());
        let mut c = Confirm::new(list);
        assert!(c.can_slide());
        assert!(c.slid());
        assert!(may_start(&t, Some(&c)));
    }

    #[test]
    fn another_choice_makes_the_confirmation_worthless() {
        let l = disks();
        let first = vec![target(&l, "nvme0n1", true), target(&l, "sda", false)];
        let c = confirmed(Listing::new(&first, &[], &l).unwrap());
        assert!(may_start(&first, Some(&c)));
        // Another photos disk, one disk more, one less, the order.
        for other in [
            vec![target(&l, "nvme0n1", true), target(&l, "sdb", false)],
            vec![
                target(&l, "nvme0n1", true),
                target(&l, "sda", false),
                target(&l, "sdb", false),
            ],
            vec![target(&l, "nvme0n1", true)],
        ] {
            assert!(!may_start(&other, Some(&c)), "{other:?}");
        }
        // The same names, but the system on it, its size, its model or its
        // files are not what was confirmed.
        for change in 0..4 {
            let mut other = first.clone();
            match change {
                0 => other[0].delete_os = false,
                1 => other[1].disk.size_bytes += 1,
                2 => other[1].disk.model = "Another".into(),
                _ => other[1].disk.contents = vec!["ntfs \"Photos\" (1 TB)".into()],
            }
            assert!(!may_start(&other, Some(&c)), "change {change}");
        }
    }

    #[test]
    fn every_disk_is_named_on_the_right_side() {
        let l = disks();
        let t = vec![target(&l, "nvme0n1", true), target(&l, "sdb", false)];
        let p = Listing::new(&t, &["sdd".into()], &l).unwrap();
        let names = |r: &[Row]| r.iter().map(|x| x.disk.clone()).collect::<Vec<_>>();
        assert_eq!(names(&p.erased), ["nvme0n1", "sdb"]);
        assert_eq!(names(&p.kept), ["sda", "sdc", "sdd"]);
        assert_eq!(p.erased.len() + p.kept.len(), l.len(), "none left out");
        let tx = texts();
        assert_eq!(
            p.erased[0].what.text(&tx),
            "Windows, its programs and all files"
        );
        assert_eq!(p.erased[0].title, "Internal disk");
        assert_eq!(p.erased[1].what.text(&tx), "All files on it (Photos)");
        assert_eq!(p.kept[1].what.key, "erase.kept.stick");
        assert_eq!(p.kept[2].what.key, "erase.kept.archive");
        assert!(p.loses_something());
    }

    #[test]
    fn two_disks_that_look_the_same_show_their_kernel_names() {
        let mut l = disks();
        let (model, size) = (l[1].model.clone(), l[1].size.clone());
        l[2].model = model.clone();
        l[2].size = size;
        let t = vec![target(&l, "sda", false)];
        let p = Listing::new(&t, &[], &l).unwrap();
        assert_eq!(p.erased[0].title, format!("{model} (sda)"));
        assert!(p.kept.iter().any(|r| r.title == format!("{model} (sdb)")));
    }

    #[test]
    fn disks_that_changed_are_refused() {
        let l = disks();
        let files = vec![target(&l, "sdb", false)];
        let windows = vec![target(&l, "nvme0n1", true)];
        // Unplugged.
        let gone: Vec<Disk> = l.iter().filter(|d| d.name != "sdb").cloned().collect();
        assert_eq!(Listing::new(&files, &[], &gone), Err(Changed("sdb".into())));
        // Another disk under the same name, or with other files.
        for change in 0..4 {
            let mut m = l.clone();
            let d = m.iter_mut().find(|d| d.name == "sdb").unwrap();
            match change {
                0 => d.model = "Someone else's disk".into(),
                1 => d.size_bytes += 1,
                2 => d.contents.push("ext4 \"Work\" (10 GB)".into()),
                _ => d.size_bytes = 0,
            }
            assert_eq!(
                Listing::new(&files, &[], &m),
                Err(Changed("sdb".into())),
                "{change}"
            );
        }
        // Windows is no longer on the disk whose Windows was to be deleted.
        let mut m = l.clone();
        m[0].offers = Value::Null;
        assert_eq!(
            Listing::new(&windows, &[], &m),
            Err(Changed("nvme0n1".into()))
        );
        // A size alpd does not give is never good enough.
        let mut zero = files.clone();
        zero[0].disk.size_bytes = 0;
        let mut m = l.clone();
        m.iter_mut().find(|d| d.name == "sdb").unwrap().size_bytes = 0;
        assert!(Listing::new(&zero, &[], &m).is_err());
    }

    #[test]
    fn the_stick_an_old_archive_or_a_disk_twice_is_never_erased() {
        let l = disks();
        for name in ["sdc", "sdd"] {
            let t = vec![target(&l, name, false)];
            assert!(Listing::new(&t, &[], &l).is_err(), "{name}");
        }
        let t = vec![target(&l, "sdb", false)];
        assert!(Listing::new(&t, &["sdb".into()], &l).is_err());
        let twice = vec![t[0].clone(), t[0].clone()];
        assert!(Listing::new(&twice, &[], &l).is_err());
    }

    #[test]
    fn the_gate_opens_once_and_only_for_what_was_shown() {
        let l = disks();
        let t = vec![target(&l, "nvme0n1", true), target(&l, "sdb", false)];
        let page = || Listing::new(&t, &[], &l).unwrap();
        let mut g = Gate::default();
        assert!(!g.pass(&t), "the page never opened");
        // Not shown yet (the disks are still being read), then shown.
        let n = g.ask();
        assert!(g.is_current(n));
        assert!(!g.slid() && !g.tick(true));
        g.show(page());
        assert!(!g.slid(), "the tick is needed");
        assert!(g.tick(true));
        assert!(g.slid());
        assert!(g.pass(&t));
        // Used up: a second start asks again.
        assert!(!g.pass(&t));
    }

    #[test]
    fn going_back_or_another_disk_shuts_the_gate() {
        let l = disks();
        let t = vec![target(&l, "sdb", false)];
        let other = vec![target(&l, "nvme0n1", true)];
        let confirmed = || {
            let mut g = Gate::default();
            g.ask();
            g.show(Listing::new(&t, &[], &l).unwrap());
            g.tick(true);
            assert!(g.slid());
            g
        };
        // Back, Cancel, a new pick, another page.
        let mut g = confirmed();
        g.shut();
        assert!(!g.pass(&t));
        // The page opened again.
        let mut g = confirmed();
        g.ask();
        assert!(!g.pass(&t));
        // Confirmed for one disk, asked for another: no, and the no also
        // uses the confirmation up.
        let mut g = confirmed();
        assert!(!g.pass(&other));
        assert!(!g.pass(&t));
        // A disk list asked for before the person left is not shown.
        let mut g = Gate::default();
        let n = g.ask();
        g.shut();
        assert!(!g.is_current(n));
        let first = g.ask();
        let second = g.ask();
        assert!(!g.is_current(first) && g.is_current(second));
    }

    #[test]
    fn nothing_to_erase_passes_without_the_page() {
        assert!(Gate::default().pass(&[]));
    }

    #[test]
    fn delete_os_belongs_to_the_disk_it_names() {
        let l = disks();
        let e: Vec<Erasable> = ["nvme0n1", "sda"]
            .iter()
            .map(|n| target(&l, n, false).disk)
            .collect();
        let t = Target::list(&e, Some("nvme0n1"));
        assert_eq!(
            t.iter().map(|t| t.delete_os).collect::<Vec<_>>(),
            [true, false]
        );
        assert!(t[0].loses() && !t[1].loses());
        assert!(Target::list(&e, None).iter().all(|t| !t.delete_os));
    }

    #[test]
    fn an_offer_without_its_guard_is_refused() {
        let ok = json!({"do": "delete", "loss": "windows",
            "confirm": ["live_stick_only", "popup", "stop", "last_chance"]});
        assert!(offer_ok(&ok));
        assert!(offer_ok(&json!({"do": "use"})));
        assert!(offer_ok(&json!({"do": "restore"})));
        for c in [
            json!([]),
            json!(["popup", "stop"]),
            json!(["something_new", "last_chance"]),
            json!("last_chance"),
            Value::Null,
        ] {
            assert!(!offer_ok(&json!({"do": "delete", "confirm": c})), "{c}");
        }
        assert!(!offer_ok(&json!({"do": "destroy"})));
    }

    #[test]
    fn every_text_exists() {
        let t = texts();
        for k in KEYS {
            assert!(t.get(k).is_some(), "missing text {k}");
        }
    }
}
