// SPDX-License-Identifier: AGPL-3.0-or-later
//! The disks of an answer in the words of the pages after it: the strip of
//! the lock page, the lines of "Ready to set up", and what "Setting up"
//! deletes first.

use crate::drive_icons::Drive;
use crate::i18n::Texts;
use crate::model::install::Disk;

use super::{For, Gone, Loss, Plan, gone, loss_on, named, own, places, start_stick};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spot {
    pub disk: String,
    pub drive: Drive,
    /// "Internal disk", or the disk's own name.
    pub name: String,
    pub size: String,
    /// What is deleted on it; `None`: it is empty.
    pub loss: Option<Loss>,
}

impl Spot {
    /// "WD Elements, 4 TB".
    pub fn line(&self) -> String {
        match self.size.is_empty() {
            true => self.name.clone(),
            false => format!("{}, {}", self.name, self.size),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spots {
    /// The name of the stick ALP-OS started from.
    pub stick: String,
    /// Where ALP-OS goes; `None`: it stays where it runs now.
    pub system: Option<Spot>,
    pub archive: Spot,
    /// The second disk, and whether it adds space (or is a second copy).
    pub second: Option<(Spot, bool)>,
    /// The archive's disks stay as they are: the open archive comes along.
    /// Its other disks, each as on a line.
    pub kept: Option<Vec<String>>,
    pub gone: Vec<Gone>,
}

impl Spots {
    fn all(&self) -> impl Iterator<Item = &Spot> {
        let second = self.second.iter().map(|(s, _)| s);
        self.system.iter().chain([&self.archive]).chain(second)
    }

    /// Is this disk part of the answer?
    pub fn has(&self, disk: &str) -> bool {
        self.all().any(|s| s.disk == disk)
    }

    /// "Internal disk · 512 GB" on the lock page, a second disk after it.
    pub fn strip(&self, t: &Texts) -> String {
        let one = |s: &Spot| match s.size.is_empty() {
            true => s.name.clone(),
            false => format!("{} \u{b7} {}", s.name, s.size),
        };
        match &self.second {
            None => one(&self.archive),
            Some((s, _)) => t.fill(
                "lockp.strip.two",
                &[("a", &one(&self.archive)), ("b", &one(s))],
            ),
        }
    }

    /// The archive's disks on "Ready to set up".
    pub fn archive_line(&self, t: &Texts) -> String {
        if let Some(more) = &self.kept {
            let mut all = vec![self.archive.line()];
            all.extend(more.iter().cloned());
            // Each disk on a line of its own.
            return all.join("\n");
        }
        match &self.second {
            None => self.archive.line(),
            Some((s, all_space)) => {
                let key = match all_space {
                    true => "summary.two.space",
                    false => "summary.two.copy",
                };
                t.fill(key, &[("a", &self.archive.line()), ("b", &s.line())])
            }
        }
    }

    /// The archive's disks are deleted for this.
    pub fn archive_loss(&self) -> Option<Loss> {
        self.archive
            .loss
            .or(self.second.as_ref().and_then(|(s, _)| s.loss))
    }
}

/// `None` when a disk of the plan is not connected any more.
pub fn spots(t: &Texts, disks: &[Disk], p: &Plan) -> Option<Spots> {
    let (mut system, mut archive, mut second) = (None, None, None);
    for (what, card) in places(disks, p) {
        let d = disks.iter().find(|d| d.name == card.disk)?;
        let spot = Spot {
            disk: d.name.clone(),
            drive: Drive::of_disk(d),
            name: named(t, disks, d).short,
            size: d.size.clone(),
            loss: loss_on(&card),
        };
        match what {
            For::System => system = Some(spot),
            For::Archive => archive = Some(spot),
            For::Second => {
                let all_space = p.second.as_ref().is_some_and(|(_, all)| *all);
                second = Some((spot, all_space));
            }
        }
    }
    let stick = disks.iter().find(|d| start_stick(d));
    Some(Spots {
        stick: stick.map(|d| d.model.clone()).unwrap_or_default(),
        system,
        archive: archive?,
        second,
        kept: p.keep.then(|| {
            let more = own(disks).filter(|d| d.name != p.archive);
            more.map(|d| named(t, disks, d).said).collect()
        }),
        gone: gone(t, disks, p),
    })
}
