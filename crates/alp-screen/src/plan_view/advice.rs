// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Find the best option" (demo 0.70): the disks that were found, and what
//! alpd suggests for them, in words. Pure: `plan/assistant.rs` draws it.

use serde_json::Value;

use super::{Os, Plan, advised, desktop_os, named, possible, start_stick};
use crate::drive_icons::{Drive, System};
use crate::i18n::{Texts, escaped};
use crate::model::install::Disk;
use crate::pictures::{self, Computer, Picture};
use crate::start::Rating;

/// The pages of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Step {
    #[default]
    Look,
    /// Only where a system was found on a disk inside.
    Keep,
    Suggest,
}

/// Where the person is in the window, and what was answered.
#[derive(Debug, Default)]
pub struct Guide {
    step: Step,
    keep: Option<bool>,
    picked: Option<Plan>,
}

impl Guide {
    /// The page that shows; a system that went away with its disk is not
    /// asked about.
    pub fn step(&self, os: bool) -> Step {
        match self.step {
            Step::Keep if !os => Step::Look,
            s => s,
        }
    }

    /// Which page this is, and how many there are.
    pub fn bars(&self, os: bool) -> (usize, usize) {
        let all = if os { 3 } else { 2 };
        let now = match self.step(os) {
            Step::Look => 1,
            Step::Keep => 2,
            Step::Suggest => all,
        };
        (now, all)
    }

    pub fn keep(&self, os: bool) -> Option<bool> {
        self.keep.filter(|_| os)
    }

    pub fn next(&mut self, os: bool) {
        self.step = match self.step(os) {
            Step::Look if os => Step::Keep,
            Step::Keep if self.keep.is_none() => Step::Keep,
            _ => Step::Suggest,
        };
    }

    /// `false`: there is nothing before this page.
    pub fn back(&mut self, os: bool) -> bool {
        let now = self.step(os);
        self.step = match now {
            Step::Suggest if os => Step::Keep,
            _ => Step::Look,
        };
        now != Step::Look
    }

    /// An answer to "Do you want to keep Windows?"; the same once more goes
    /// on.
    pub fn answer(&mut self, keep: bool) {
        if self.keep == Some(keep) {
            self.step = Step::Suggest;
        }
        self.keep = Some(keep);
        self.picked = None;
    }

    /// The disks are looked for again: from the first page.
    pub fn again(&mut self) {
        self.step = Step::Look;
    }

    /// Which of the suggestions is open: the first, until another is
    /// pressed.
    pub fn open(&self, all: &[Choice]) -> usize {
        let at = |p: &Plan| all.iter().position(|c| c.plan == *p);
        self.picked.as_ref().and_then(at).unwrap_or(0)
    }

    pub fn pick(&mut self, p: &Plan) {
        self.picked = Some(p.clone());
    }
}

/// A text about this computer: `{pc}` is what it is.
fn about(t: &Texts, on: Computer, key: &str, with: &[(&str, &str)]) -> String {
    let pc = t.t(match on {
        Computer::Laptop => "pc.laptop",
        Computer::Desktop => "pc.computer",
    });
    let mut all = vec![("pc", pc.as_str())];
    all.extend_from_slice(with);
    t.fill(key, &all)
}

/// A line of "Disks we found".
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub drive: Drive,
    /// "Disk inside · 512 GB".
    pub name: String,
    pub line: String,
    /// ALP-OS runs from it.
    pub start: bool,
    /// The system on it, for the computer's picture and the chip.
    pub system: Option<&'static str>,
}

/// The stick first, then the disks inside, then the others.
pub fn found(t: &Texts, on: Computer, disks: &[Disk]) -> Vec<Found> {
    let inside = |d: &Disk| d.internal == Some(true);
    let mut all: Vec<&Disk> = disks.iter().collect();
    all.sort_by_key(|d| (!start_stick(d), !inside(d)));
    let alone = disks
        .iter()
        .filter(|d| inside(d) && !start_stick(d))
        .count()
        == 1;
    let size = |name: String, d: &Disk| match d.size.is_empty() {
        true => name,
        false => format!("{name} \u{b7} {}", d.size),
    };
    all.into_iter()
        .map(|d| {
            let start = start_stick(d);
            let system = desktop_os(d);
            let name = match () {
                () if start => t.t("plan.best.stick"),
                () if inside(d) && alone => t.t("plan.best.inside"),
                () => named(t, disks, d).short,
            };
            let at = match inside(d) {
                true => about(t, on, "plan.best.at.inside", &[]),
                false => t.t("plan.best.at.plugged"),
            };
            let on_it = match system {
                Some(os) => t.fill("plan.best.on.os", &[("os", os)]),
                None if d.reopenable => t.t("plan.best.on.old"),
                None if d.contents.is_empty() => t.t("plan.mark.empty"),
                None => t.t("plan.best.on.files"),
            };
            let line = match () {
                () if start => t.t("plan.best.stick.d"),
                // What is on them says enough.
                () if system.is_none() && !d.contents.is_empty() => on_it,
                () => format!("{at} \u{b7} {on_it}"),
            };
            Found {
                drive: Drive::of_disk(d),
                name: size(name, d),
                line,
                start,
                system,
            }
        })
        .collect()
}

/// The words beside the rating.
pub fn rating(t: &Texts, r: &Rating) -> [String; 3] {
    let level = match r.search.as_str() {
        "rating.search.small" => 1,
        "rating.search.medium" => 2,
        _ => 0,
    };
    let fill = |key: &str, n: u8| t.fill(key, &[("n", &n.to_string())]);
    [
        fill("plan.best.rating", r.score),
        t.t(match r.score {
            0..2 => "plan.best.rating.old",
            2..5 => "plan.best.rating.slow",
            _ => "plan.best.rating.good",
        }),
        match level {
            0 => t.t("plan.best.search.none"),
            n => fill("plan.best.search", n),
        },
    ]
}

/// One of the setups alpd suggests.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub plan: Plan,
    pub title: String,
    pub say: String,
    /// Markup, behind the "?".
    pub why: String,
    /// The stick has to stay plugged in.
    pub stays: bool,
    /// The system that is deleted for it.
    pub deletes: Option<&'static str>,
    pub picture: Picture,
}

/// The answer to "Do you want to keep Windows?" picks alpd's advice; the
/// first one is recommended.
pub fn choices(
    t: &Texts,
    on: Computer,
    disks: &[Disk],
    best: &Value,
    keep: Option<bool>,
) -> Vec<Choice> {
    let a = &best[if keep == Some(true) {
        "keep_os"
    } else {
        "advice"
    }];
    let main = a["main"].as_array().cloned().unwrap_or_default();
    let small = Some(a["small"].clone()).filter(|s| !s.is_null());
    let all = main
        .iter()
        .map(|c| (c, false))
        .chain(small.iter().map(|c| (c, true)));
    all.filter_map(|(c, small)| choice(t, on, disks, c, small, keep))
        .collect()
}

fn choice(
    t: &Texts,
    on: Computer,
    disks: &[Disk],
    c: &Value,
    small: bool,
    keep: Option<bool>,
) -> Option<Choice> {
    let plan = advised(c).filter(|p| possible(disks, p))?;
    let disk = |name: &str| disks.iter().find(|d| d.name == name);
    let archive = disk(&plan.archive)?;
    let inside = archive.internal == Some(true);
    let kind = Drive::of_disk(archive).word();
    let goes = {
        let n = named(t, disks, archive);
        if inside { n.whole } else { n.short }
    };
    let say = |key: &str| about(t, on, key, &[("disk", &goes), ("kind", kind)]);
    let os = disks
        .iter()
        .filter(|d| d.internal == Some(true))
        .find_map(desktop_os);
    let (way, scene) = match &plan.os {
        Os::Disk(_) => ('b', pictures::Plan::Installed { inside }),
        Os::Stick if c["way"] == "internal" => ('c', pictures::Plan::Stick { inside: true }),
        Os::Stick => ('a', pictures::Plan::Stick { inside }),
    };
    let (why, get) = match way {
        'a' => {
            let why = match os.filter(|_| keep == Some(true)) {
                Some(os) => t.fill("plan.best.a.why.keep", &[("os", os)]),
                None => say("plan.best.a.why"),
            };
            let what = os.map_or_else(|| say("plan.best.a.get.your"), str::to_string);
            let to = match inside {
                true => goes.clone(),
                false => t.t("plan.best.a.get.disk"),
            };
            (
                why,
                t.fill("plan.best.a.get", &[("what", &what), ("disk", &to)]),
            )
        }
        'b' => (
            t.t(match on {
                Computer::Desktop => "plan.best.b.why.desktop",
                Computer::Laptop => "plan.best.b.why",
            }),
            say("plan.best.b.get"),
        ),
        _ => (
            t.t(match kind {
                "HDD" => "plan.best.c.why.hdd",
                _ => "plan.best.c.why.ssd",
            }),
            say("plan.best.c.get"),
        ),
    };
    let lines = match way {
        'a' => ["stick", "starts", "todisk"],
        'b' => ["install", "runs", "other"],
        _ => ["fromstick", "inside", "keep"],
    };
    Some(Choice {
        title: say(&format!(
            "plan.best.{way}{}",
            if small { ".or" } else { "" }
        )),
        say: say(&format!("plan.best.{way}.say")),
        why: t.fill(
            "plan.best.why",
            &[("why", &escaped(&why)), ("get", &escaped(&get))],
        ),
        stays: way == 'c',
        deletes: c["deletes"].as_str().and_then(disk).and_then(desktop_os),
        picture: Picture::Best {
            on,
            plan: scene,
            kind: kind.to_string(),
            names: ["disk.map.os", "disk.map.archive"].map(|k| t.t(k)),
            lines: lines.map(|l| say(&format!("plan.best.s.{l}"))),
        },
        plan,
    })
}

/// No suggestion: what is missing, as markup.
pub fn missing(t: &Texts, on: Computer, os: Option<&str>) -> String {
    let plug = t.t(match on {
        Computer::Laptop => "plan.best.none.laptop",
        Computer::Desktop => "plan.best.none.desktop",
    });
    match os {
        Some(os) => format!("{} {plug}", t.fill("plan.best.none.keep", &[("os", os)])),
        None => plug,
    }
}

/// The two moving pictures of "Do you want to keep Windows?".
pub fn keep_picture(
    t: &Texts,
    on: Computer,
    disks: &[Disk],
    keep: bool,
    os: &'static str,
) -> Option<Picture> {
    let keys: &[&str] = match keep {
        true => &["m.running", "s.stick", "m.runs", "m.remove", "m.back"],
        false => &["m.this", "m.photo", "m.saved"],
    };
    Some(Picture::Choice {
        on,
        keep,
        os: System::parse(os)?,
        kinds: disks
            .iter()
            .filter(|d| d.internal == Some(true) && !start_stick(d))
            .map(|d| Drive::of_disk(d).word().to_string())
            .take(2)
            .collect(),
        lines: keys
            .iter()
            .map(|k| t.fill(&format!("plan.best.{k}"), &[("os", os)]))
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::tests::{home, t};
    use super::*;

    /// A laptop with Windows on its only disk, as alp-installer answers.
    fn best() -> Value {
        let on = |way: &str, system: &str, archive: &str, deletes: Option<&str>| json!({"way": way, "system": system, "archive": archive, "deletes": deletes});
        let stick = on("live", "sdc", "sda", None);
        let inside = [
            on("internal", "sdc", "nvme0n1", Some("nvme0n1")),
            on("full", "nvme0n1", "sda", Some("nvme0n1")),
        ];
        json!({
            "advice": {"main": inside, "small": stick},
            "keep_os": {"main": [stick], "small": null},
        })
    }

    #[test]
    fn every_disk_says_what_it_is() {
        let v = found(&t(), Computer::Laptop, &home());
        assert!(v[0].start);
        assert_eq!(v[0].line, "ALP-OS is running from it");
        let inside = v.iter().find(|f| f.system.is_some()).unwrap();
        assert_eq!(inside.line, "Inside the laptop \u{b7} Windows is on it");
        assert_eq!(inside.name, "Disk inside \u{b7} 512 GB");
        assert!(v.iter().any(|f| f.line == "Contains files"));
    }

    #[test]
    fn the_window_asks_about_a_system_only_when_there_is_one() {
        let mut g = Guide::default();
        assert_eq!(g.bars(false), (1, 2));
        g.next(false);
        assert_eq!((g.step(false), g.bars(false)), (Step::Suggest, (2, 2)));
        assert!(g.back(false));
        assert!(!g.back(false));

        g.next(true);
        g.next(true);
        assert_eq!((g.step(true), g.bars(true)), (Step::Keep, (2, 3)));
        g.answer(true);
        assert_eq!(g.step(true), Step::Keep);
        g.answer(false);
        g.answer(false);
        assert_eq!(g.step(true), Step::Suggest);
        assert_eq!((g.keep(true), g.keep(false)), (Some(false), None));
        g.back(true);
        // Its disk was pulled out.
        assert_eq!(g.step(false), Step::Look);
    }

    #[test]
    fn the_suggestion_that_was_opened_stays_open() {
        let v = choices(&t(), Computer::Laptop, &home(), &best(), Some(false));
        let mut g = Guide::default();
        assert_eq!(g.open(&v), 0);
        g.pick(&v[1].plan);
        assert_eq!(g.open(&v), 1);
        assert_eq!(g.open(&v[..1]), 0);
        g.answer(true);
        assert_eq!(g.open(&v), 0);
    }

    #[test]
    fn keeping_the_system_leaves_the_stick_only() {
        let v = choices(&t(), Computer::Laptop, &home(), &best(), Some(true));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].title, "Run from the USB stick");
        assert_eq!((v[0].deletes, v[0].stays), (None, false));
        assert!(
            v[0].why
                .contains("You want to keep Windows. This keeps it.")
        );
    }

    #[test]
    fn what_deletes_the_system_says_so() {
        let v = choices(&t(), Computer::Laptop, &home(), &best(), Some(false));
        let said: Vec<_> = v.iter().map(|c| (c.title.as_str(), c.deletes)).collect();
        assert_eq!(
            said,
            [
                ("Keep ALP-Archive inside this laptop", Some("Windows")),
                ("Install on this laptop", Some("Windows")),
                ("Or run from the USB stick", None),
            ]
        );
        assert!(v.iter().all(|c| possible(&home(), &c.plan)));
    }
}
