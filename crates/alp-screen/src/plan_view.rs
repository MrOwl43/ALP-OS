// SPDX-License-Identifier: AGPL-3.0-or-later
//! The setup's plan (demo 0.70: Welcome, "Where should ALP-OS run?",
//! "Manual installation" and "Your setup"): which disk ALP-OS goes on,
//! which one keeps the archive, and what is deleted for it. Pure, so the
//! rules are tested here; `plan.rs` and its files draw the pages.
//!
//! Every choice is made of the actions alpd sent with the disks
//! ([`crate::disk_cards`]): a disk without one cannot be picked, and what
//! deletes something is only agreed to on the warning pages
//! ([`crate::delete_wizard`]). Nothing is written before "Ready to set up".

use serde_json::{Value, json};

use crate::disk_cards::{self, Card, Cards, Page, StickPick, StickWay};
use crate::drive_icons::{Drive, Kind, System};
use crate::i18n::Texts;
use crate::model::install::{self, Disk};

/// Where ALP-OS runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Os {
    /// From the USB stick it was started from.
    Stick,
    /// Installed on this disk.
    Disk(String),
}

/// The disks of the setup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub os: Os,
    pub archive: String,
    /// A second disk for the archive; `true`: the space of both, instead of
    /// a second copy.
    pub second: Option<(String, bool)>,
    /// The archive this ALP-OS has open comes along: `archive` is a disk of
    /// it, and nothing is deleted on any of its disks.
    pub keep: bool,
}

impl Plan {
    fn of(os: Os, archive: &str) -> Plan {
        Plan {
            os,
            archive: archive.into(),
            second: None,
            keep: false,
        }
    }

    /// Only ALP-OS moves, to `system`; `None`: no disk of an archive that
    /// is open here.
    fn keeping(disks: &[Disk], system: &str) -> Option<Plan> {
        let archive = own(disks).next()?;
        Some(Plan {
            keep: true,
            ..Plan::of(Os::Disk(system.into()), &archive.name)
        })
    }
}

/// The disks of the archive this ALP-OS has open.
fn own(disks: &[Disk]) -> impl Iterator<Item = &Disk> {
    disks.iter().filter(|d| d.own)
}

/// The two cards of Welcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// "Run Live-OS from USB Stick".
    Keep,
    /// "Use PC as Archive Only".
    Archive,
}

/// The two cards of "Where should ALP-OS run?".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Run {
    Stick,
    Inside,
}

/// What fits this computer, from its disks and alpd's advice.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Fits {
    /// The operating system on a disk inside.
    pub os: Option<&'static str>,
    /// Is there a disk inside at all, and is it a hard disk?
    pub inside: bool,
    pub hdd: bool,
    keep: Option<Plan>,
    stick: Option<Plan>,
    full: Option<Plan>,
    /// The advice's first choice runs from the stick and keeps everything.
    keep_first: bool,
    any: bool,
}

/// The operating system on this disk, by its name.
pub fn desktop_os(d: &Disk) -> Option<&'static str> {
    System::on_disk(d).map(System::name)
}

fn start_stick(d: &Disk) -> bool {
    d.offers
        .as_object()
        .is_some_and(|pages| pages.values().any(|o| o["why"] == "start_stick"))
}

/// `best` is alpd's advice (`live/install/disks`, `best`).
pub fn fits(disks: &[Disk], best: &Value) -> Fits {
    let inside: Vec<&Disk> = disks
        .iter()
        .filter(|d| d.internal == Some(true) && !start_stick(d))
        .collect();
    let list = |a: &Value| -> Vec<Value> {
        let mut v = a["main"].as_array().cloned().unwrap_or_default();
        v.extend((!a["small"].is_null()).then(|| a["small"].clone()));
        v
    };
    let all = list(&best["advice"]);
    let way = |k: &str| {
        all.iter()
            .find(|c| c["way"] == k)
            .and_then(advised)
            .filter(|p| possible(disks, p))
    };
    let stick = way("internal");
    let archive = stick
        .as_ref()
        .and_then(|p| inside.iter().find(|d| d.name == p.archive));
    Fits {
        os: inside.iter().find_map(|d| desktop_os(d)),
        inside: !inside.is_empty(),
        hdd: archive.or(inside.first()).is_some_and(|d| d.kind == "hdd"),
        keep: way("live"),
        stick,
        full: way("full"),
        keep_first: all.first().is_some_and(|c| c["way"] == "live"),
        any: !all.is_empty(),
    }
}

/// A choice of alpd's advice.
pub fn advised(c: &Value) -> Option<Plan> {
    let archive = c["archive"].as_str()?;
    Some(match c["way"].as_str()? {
        "full" => Plan::of(Os::Disk(c["system"].as_str()?.into()), archive),
        "live" | "internal" => Plan::of(Os::Stick, archive),
        _ => return None,
    })
}

impl Fits {
    /// Welcome's recommended card: a computer without another system on it
    /// becomes the archive, any other keeps what it has.
    pub fn recommended(&self) -> Use {
        if self.inside && self.os.is_none() && self.any && !self.keep_first {
            Use::Archive
        } else {
            Use::Keep
        }
    }

    /// The recommended place for ALP-OS once the computer is the archive.
    pub fn run(&self) -> Run {
        if self.stick.is_some() && self.inside && !self.hdd {
            Run::Stick
        } else if self.full.is_some() || self.stick.is_none() {
            Run::Inside
        } else {
            Run::Stick
        }
    }

    /// The disks of an answer; `None`: the person picks the archive's disk
    /// from the list of that way.
    pub fn plan(&self, what: Use, run: Run) -> Option<Plan> {
        match (what, run) {
            (Use::Keep, _) => self.keep.clone(),
            (Use::Archive, Run::Stick) => self.stick.clone(),
            (Use::Archive, Run::Inside) => self.full.clone(),
        }
    }
}

/// What is deleted on a disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loss {
    Os(System),
    /// An ALP-OS that does not run now, with any archive beside it.
    AlpOs,
    Archive,
    Files,
    /// What ALP-OS cannot look inside, or does not know.
    Everything,
}

impl Loss {
    /// `None`: this action deletes nothing.
    pub fn of(action: &Value) -> Option<Loss> {
        Some(match (action["do"].as_str()?, action["loss"].as_str()) {
            ("destroy", _) | ("delete", Some("old_archive")) => Loss::Archive,
            ("delete", Some(w)) if System::parse(w).is_some() => Loss::Os(System::parse(w)?),
            ("delete", Some("alp_os")) => Loss::AlpOs,
            ("delete", Some("files")) => Loss::Files,
            ("delete", _) => Loss::Everything,
            _ => return None,
        })
    }

    fn system(self, t: &Texts) -> Option<String> {
        Some(match self {
            Loss::Os(os) => os.name().into(),
            Loss::AlpOs => t.t("plan.loss.alpos"),
            _ => return None,
        })
    }

    /// The system at the start of a sentence: "The old ALP-OS"; "macOS" is
    /// a name and keeps its small letter.
    fn system_first(self, t: &Texts) -> Option<String> {
        let os = self.system(t)?;
        Some(match self {
            Loss::Os(System::MacOs) => os,
            _ => capital(&os),
        })
    }

    /// "Windows will be deleted."
    pub fn chip(self, t: &Texts) -> String {
        match self.system_first(t) {
            Some(os) => t.fill("plan.chip.os", &[("os", &os)]),
            None => t.t("plan.chip.all"),
        }
    }

    /// "Windows will be deleted", on a line without a full stop.
    pub fn will(self, t: &Texts) -> String {
        match self.system_first(t) {
            Some(os) => t.fill("plan.will.os", &[("os", &os)]),
            None => t.t("plan.will.all"),
        }
    }

    /// What is on the disk now, at the start of a line; `None` for files.
    pub fn holds(self, t: &Texts) -> Option<String> {
        match self {
            Loss::Archive => Some(t.t("plan.holds.archive")),
            _ => self.system_first(t),
        }
    }

    /// The red button of "Your setup"; `system`: ALP-OS goes on that disk.
    pub fn button(self, t: &Texts, system: bool) -> String {
        let os = self.system(t).unwrap_or_default();
        let key = match self {
            Loss::Os(_) | Loss::AlpOs if system => "plan.go.os.install",
            Loss::Os(_) | Loss::AlpOs => "plan.go.os",
            Loss::Archive => "plan.go.archive",
            Loss::Everything => "plan.go.all",
            Loss::Files => "plan.go.files",
        };
        t.fill(key, &[("os", &os)])
    }

    /// The mark of a disk in "Manual installation".
    fn mark(self, t: &Texts) -> String {
        match self {
            Loss::Archive => t.t("plan.mark.archive"),
            Loss::Files => t.t("plan.mark.files"),
            Loss::Everything => t.t("plan.mark.all"),
            _ => t.fill(
                "plan.mark.os",
                &[("os", &self.system(t).unwrap_or_default())],
            ),
        }
    }
}

/// `s` with a capital first letter.
fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

/// A disk of the plan that is deleted once setup starts, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gone {
    pub disk: String,
    /// The disk's own name, as the installer's progress says it.
    pub model: String,
    pub loss: Loss,
    /// "internal disk (512 GB)", "WD Elements (4 TB)".
    pub name: String,
}

impl Gone {
    /// "Windows and all files on the internal disk (512 GB)".
    pub fn what(&self, t: &Texts) -> String {
        let os = self.loss.system(t);
        let key = match self.loss {
            Loss::Archive => "plan.gone.archive",
            _ if os.is_some() => "plan.gone.os",
            _ => "plan.gone.files",
        };
        t.fill(
            key,
            &[("os", &os.unwrap_or_default()), ("disk", &self.name)],
        )
    }
}

/// The names of a disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// "Internal disk", or the disk's own name.
    pub short: String,
    /// With the system on it: "Internal disk (Windows)".
    pub long: String,
    /// In a sentence, after "the": "internal disk (512 GB)".
    pub said: String,
    /// In a sentence, with its article: "the internal disk (512 GB)",
    /// "WD Elements (4 TB)".
    pub whole: String,
}

/// The only disk inside is "Internal disk"; any other has its own name.
pub fn named(t: &Texts, disks: &[Disk], d: &Disk) -> Named {
    let inside = |d: &&Disk| d.internal == Some(true) && !start_stick(d);
    if inside(&d) && disks.iter().filter(inside).count() == 1 {
        let short = t.t("plan.internal");
        let said = format!("{} ({})", t.t("plan.internal.said"), d.size);
        return Named {
            long: match desktop_os(d) {
                Some(os) => format!("{short} ({os})"),
                None => short.clone(),
            },
            whole: t.fill("plan.internal.the", &[("disk", &said)]),
            short,
            said,
        };
    }
    let own = if d.model.is_empty() {
        &d.name
    } else {
        &d.model
    };
    Named {
        short: own.clone(),
        long: match desktop_os(d) {
            Some(os) => format!("{own} ({os})"),
            None => own.clone(),
        },
        said: format!("{own} ({})", d.size),
        whole: format!("{own} ({})", d.size),
    }
}

/// The card with the name its disk has on "Your setup", so that a warning
/// names the disk a person just saw.
pub fn name_card(t: &Texts, disks: &[Disk], c: &mut Card) {
    if let Some(d) = disks.iter().find(|d| d.name == c.disk) {
        let n = named(t, disks, d);
        (c.title, c.said) = (n.short, n.whole);
    }
}

/// The way of the stick's setup that keeps the archive on this disk; `None`
/// when alpd cannot place the disk.
fn way_of(d: &Disk) -> Option<StickWay> {
    d.internal.map(|i| match i {
        true => StickWay::Internal,
        false => StickWay::Live,
    })
}

/// The card of a new setup on `disk`, with the one button that makes it
/// (an old archive is never opened again here).
fn card_in(cards: Cards, disk: &str) -> Option<Card> {
    let mut c = cards
        .disks
        .into_iter()
        .chain(cards.old_archives)
        .find(|c| c.disk == disk)?;
    c.buttons
        .retain(|b| matches!(b.action["do"].as_str(), Some("use" | "delete" | "destroy")));
    (!c.buttons.is_empty()).then_some(c)
}

fn system_card(disks: &[Disk], name: &str) -> Option<Card> {
    card_in(disk_cards::cards_for(disks, Page::FullSystem, None), name)
}

fn archive_card(disks: &[Disk], os: &Os, name: &str) -> Option<Card> {
    match os {
        Os::Disk(s) if s == name => None,
        Os::Disk(s) => card_in(
            disk_cards::cards_for(disks, Page::FullArchive, Some(s)),
            name,
        ),
        Os::Stick => {
            let d = disks.iter().find(|d| d.name == name)?;
            card_in(disk_cards::stick_cards(disks, way_of(d)?), name)
        }
    }
}

/// The disks that can stand beside the archive's first one.
pub fn second_cards(disks: &[Disk], p: &Plan) -> Vec<Card> {
    match &p.os {
        _ if p.keep => Vec::new(),
        Os::Disk(s) => disk_cards::second_disks(disks, &p.archive, Some(s)),
        Os::Stick => Vec::new(),
    }
}

/// Can the installer make this plan with the disks as they are now?
pub fn possible(disks: &[Disk], p: &Plan) -> bool {
    if p.keep {
        let Os::Disk(system) = &p.os else {
            return false;
        };
        let first = own(disks).next().is_some_and(|d| d.name == p.archive);
        let apart = own(disks).all(|d| d.name != *system);
        return first && apart && system_card(disks, system).is_some();
    }
    let os = match &p.os {
        Os::Stick => true,
        Os::Disk(s) => system_card(disks, s).is_some(),
    };
    let second = p
        .second
        .as_ref()
        .is_none_or(|(n, _)| second_cards(disks, p).iter().any(|c| c.disk == *n));
    os && second && archive_card(disks, &p.os, &p.archive).is_some()
}

/// The deletes the person agreed to on the warning pages: each for the very
/// disk it was shown for.
#[derive(Debug, Clone, Default)]
pub struct Agreed(Vec<(Card, Value)>);

impl Agreed {
    /// Every warning of this disk was gone through.
    pub fn add(&mut self, ask: &Ask) {
        self.0.retain(|(c, _)| c.disk != ask.card.disk);
        self.0.push((ask.card.clone(), ask.action.clone()));
    }

    fn holds(&self, c: &Card) -> bool {
        self.0.iter().any(|(was, action)| {
            (&was.disk, &was.which, &was.title) == (&c.disk, &c.which, &c.title)
                && c.buttons.first().is_some_and(|b| b.action == *action)
        })
    }

    /// Only for the disks the plan still uses, as they are now.
    pub fn keep(&mut self, disks: &[Disk], p: &Plan) {
        let now: Vec<String> = places(disks, p)
            .into_iter()
            .filter(|(_, c)| self.holds(c))
            .map(|(_, c)| c.disk)
            .collect();
        self.0.retain(|(was, _)| now.contains(&was.disk));
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// What a disk of the plan is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum For {
    System,
    Archive,
    Second,
}

/// The plan's disks with their cards, in the order they are asked about.
/// The card of a disk that is kept has no button.
fn places(disks: &[Disk], p: &Plan) -> Vec<(For, Card)> {
    let mut v = Vec::new();
    if let Os::Disk(s) = &p.os {
        v.extend(system_card(disks, s).map(|c| (For::System, c)));
    }
    if p.keep {
        let d = disks.iter().find(|d| d.name == p.archive);
        v.extend(d.map(|d| {
            let mut c = disk_cards::card(d, Page::FullArchive);
            c.buttons.clear();
            (For::Archive, c)
        }));
        return v;
    }
    v.extend(archive_card(disks, &p.os, &p.archive).map(|c| (For::Archive, c)));
    if let Some((n, _)) = &p.second {
        let second = second_cards(disks, p).into_iter().find(|c| c.disk == *n);
        v.extend(second.map(|c| (For::Second, c)));
    }
    v
}

/// The warning pages still to go through before the plan is an answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    pub what: For,
    pub card: Card,
    pub action: Value,
    pub loss: Loss,
}

pub fn ask_for(disks: &[Disk], p: &Plan, agreed: &Agreed) -> Option<Ask> {
    places(disks, p).into_iter().find_map(|(what, card)| {
        let action = card.buttons.first()?.action.clone();
        let loss = Loss::of(&action)?;
        (!agreed.holds(&card)).then_some(Ask {
            what,
            card,
            action,
            loss,
        })
    })
}

/// What is deleted on a disk of the plan; `None`: nothing.
fn loss_on(c: &Card) -> Option<Loss> {
    Loss::of(&c.buttons.first()?.action)
}

/// What the plan deletes, in words.
pub fn gone(t: &Texts, disks: &[Disk], p: &Plan) -> Vec<Gone> {
    places(disks, p)
        .into_iter()
        .filter_map(|(_, c)| {
            let d = disks.iter().find(|d| d.name == c.disk)?;
            Some(Gone {
                loss: loss_on(&c)?,
                name: named(t, disks, d).said,
                model: d.model.clone(),
                disk: c.disk,
            })
        })
        .collect()
}

/// One of the two rows of "Your setup".
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub card: Card,
    /// What is on it now, for its picture.
    pub system: Option<System>,
    pub name: String,
    /// "SSD · 512 GB", with a second disk after it.
    pub line: String,
    pub loss: Option<Loss>,
    /// The archive that is open now, and stays as it is.
    pub stays: bool,
}

/// The USB stick ALP-OS runs from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stick {
    pub name: String,
    /// "USB · 32 GB"; empty when the stick is not among the disks.
    pub line: String,
}

impl Stick {
    fn of(t: &Texts, disks: &[Disk]) -> Self {
        let d = disks.iter().find(|d| start_stick(d));
        Stick {
            name: match d.map(|d| d.model.trim()) {
                Some(m) if !m.is_empty() => m.into(),
                _ => t.t("plan.stick"),
            },
            line: d.map_or_else(String::new, |d| {
                t.fill("plan.stick.line", &[("size", &d.size)])
            }),
        }
    }
}

/// The page "Your setup".
#[derive(Debug, Clone, PartialEq)]
pub struct Yours {
    /// `None`: ALP-OS stays on the USB stick.
    pub system: Option<Row>,
    pub stick: Stick,
    pub archive: Row,
    /// "+ Add a second hard disk" or "Change the second hard disk".
    pub second: Option<String>,
    /// "Windows stays as it is." (green), or that nothing is deleted yet.
    pub note: Option<(bool, String)>,
    /// The words beside the button, and the button.
    pub why: String,
    pub go: String,
    /// The button is red and asks first.
    pub ask: Option<Ask>,
}

/// "SSD · 512 GB".
pub fn kind_and_size(c: &Card) -> String {
    [c.kind_shown.as_str(), &c.size]
        .into_iter()
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

/// `None` when the plan cannot be made with these disks (any more).
pub fn yours(t: &Texts, disks: &[Disk], p: &Plan, agreed: &Agreed) -> Option<Yours> {
    if !possible(disks, p) {
        return None;
    }
    let all = places(disks, p);
    let row = |what: For| {
        let (_, card) = all.iter().find(|(w, _)| *w == what)?;
        let d = disks.iter().find(|d| d.name == card.disk)?;
        Some(Row {
            name: named(t, disks, d).long,
            line: kind_and_size(card),
            loss: loss_on(card),
            stays: p.keep && what == For::Archive,
            system: System::on_disk(d),
            card: card.clone(),
        })
    };
    let mut archive = row(For::Archive)?;
    if p.keep {
        let mut all = vec![archive.line];
        all.extend(own(disks).skip(1).map(|d| named(t, disks, d).said));
        // Two disks: each on a line of its own.
        let between = if all.len() > 1 { "\n" } else { " \u{b7} " };
        all.push(t.t("plan.kept.nothing"));
        archive.line = all.join(between);
    }
    if let (Some((_, all_space)), Some(two)) = (&p.second, row(For::Second)) {
        let key = match all_space {
            true => "plan.two.space",
            false => "plan.two.copy",
        };
        let more = [
            ("line", archive.line.as_str()),
            ("disk", &two.name),
            ("size", &two.card.size),
        ];
        archive.line = t.fill(key, &more);
    }
    let second = if p.second.is_some() {
        Some(t.t("plan.two.change"))
    } else {
        (!second_cards(disks, p).is_empty()).then(|| t.t("plan.two.add"))
    };
    let used = |d: &Disk| all.iter().any(|(_, c)| c.disk == d.name);
    let stays = disks
        .iter()
        .filter(|d| d.internal == Some(true) && !used(d))
        .find_map(desktop_os);
    let any = all.iter().any(|(_, c)| loss_on(c).is_some());
    let ask = ask_for(disks, p, agreed);
    Some(Yours {
        system: row(For::System),
        stick: Stick::of(t, disks),
        archive,
        second,
        note: match stays {
            Some(os) => Some((true, t.fill("plan.stays", &[("os", os)]))),
            None => any.then(|| (false, t.t("plan.not.yet"))),
        },
        why: t.t(if ask.is_some() {
            "plan.why.red"
        } else {
            "plan.why.go"
        }),
        go: match &ask {
            Some(a) => a.loss.button(t, a.what == For::System),
            None => t.t("common.continue"),
        },
        ask,
    })
}

/// Which of the two disks a row of "Manual installation" is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    System,
    Archive,
}

/// The two picks of "Manual installation".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Manual {
    pub system: Option<Os>,
    pub archive: Option<String>,
}

/// The mark at the end of a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mark {
    /// Nothing is deleted.
    Green(String),
    Red(String),
    Plain(String),
    /// Not to be picked.
    Off(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ManualRow {
    /// `None`: the USB stick ALP-OS runs from.
    pub disk: Option<String>,
    pub drive: Drive,
    pub system: Option<System>,
    pub name: String,
    pub line: String,
    pub mark: Mark,
    pub enabled: bool,
    pub on: bool,
}

impl Manual {
    /// A disk chosen for one place leaves the other: the two change places
    /// where they can.
    pub fn pick(&mut self, disks: &[Disk], slot: Slot, disk: Option<&str>) {
        let was = self.clone();
        match (slot, disk) {
            (Slot::System, None) => self.system = Some(Os::Stick),
            (Slot::System, Some(d)) => {
                self.system = Some(Os::Disk(d.into()));
                if was.archive.as_deref() == Some(d) {
                    self.archive = match was.system {
                        Some(Os::Disk(o)) if o != d => Some(o),
                        _ => None,
                    };
                }
            }
            // The start stick keeps ALP-OS, never the archive.
            (Slot::Archive, None) => {}
            (Slot::Archive, Some(d)) => {
                self.archive = Some(d.into());
                if was.system == Some(Os::Disk(d.into())) {
                    self.system = was.archive.filter(|o| o != d).map(Os::Disk);
                }
            }
        }
        self.only_possible(disks, slot);
    }

    /// Takes away what the disks as they are now cannot do; `slot` was
    /// picked last, so the other one gives way.
    pub fn only_possible(&mut self, disks: &[Disk], slot: Slot) {
        if let Some(Os::Disk(s)) = &self.system
            && system_card(disks, s).is_none()
        {
            self.system = None;
        }
        let Some(a) = self.archive.clone() else {
            return;
        };
        let fits = match &self.system {
            Some(os) => archive_card(disks, os, &a).is_some(),
            None => archive_any(disks, &a).is_some(),
        };
        if !fits {
            match slot {
                Slot::System => self.archive = None,
                Slot::Archive => self.system = None,
            }
        }
        if self.system.is_none() && archive_any(disks, &a).is_none() {
            self.archive = None;
        }
    }

    pub fn plan(&self) -> Option<Plan> {
        Some(Plan::of(self.system.clone()?, self.archive.as_deref()?))
    }

    /// The rows of one list: the start stick, the disks inside, the others.
    pub fn rows(&self, t: &Texts, disks: &[Disk], slot: Slot) -> Vec<ManualRow> {
        let stick = disks.iter().find(|d| start_stick(d));
        let kind = |d: Option<&Disk>| {
            let size = d.map(|d| d.size.as_str()).unwrap_or_default();
            ["USB", size]
                .into_iter()
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
                .join(" \u{b7} ")
        };
        let mut rows = vec![ManualRow {
            disk: None,
            drive: Drive::new(Kind::Stick, true),
            system: None,
            name: t.t("plan.stick"),
            line: kind(stick),
            mark: match slot {
                Slot::System => Mark::Green(t.t("plan.mark.nothing")),
                Slot::Archive => Mark::Plain(t.t("plan.mark.inuse")),
            },
            enabled: slot == Slot::System,
            on: slot == Slot::System && self.system == Some(Os::Stick),
        }];
        let (inside, out): (Vec<&Disk>, Vec<&Disk>) = disks
            .iter()
            .filter(|d| !start_stick(d))
            .partition(|d| d.internal == Some(true));
        rows.extend(
            inside
                .into_iter()
                .chain(out)
                .filter_map(|d| self.row(t, disks, slot, d)),
        );
        rows
    }

    fn row(&self, t: &Texts, disks: &[Disk], slot: Slot, d: &Disk) -> Option<ManualRow> {
        let here = Os::Disk(d.name.clone());
        let (on, other) = match slot {
            Slot::System => (
                self.system == Some(here),
                self.archive.as_ref() == Some(&d.name),
            ),
            Slot::Archive => (
                self.archive.as_ref() == Some(&d.name),
                self.system == Some(here),
            ),
        };
        let card = match slot {
            Slot::System => system_card(disks, &d.name),
            Slot::Archive if other => archive_any(disks, &d.name),
            Slot::Archive => match &self.system {
                Some(os) => archive_card(disks, os, &d.name),
                None => archive_any(disks, &d.name),
            },
        };
        let why = match &card {
            Some(_) => String::new(),
            None => why_not(disks, slot, self, d),
        };
        let mark = match &card {
            Some(_) if other => Mark::Plain(t.t(match slot {
                Slot::System => "plan.mark.is2",
                Slot::Archive => "plan.mark.is1",
            })),
            Some(c) => match c.buttons.first().and_then(|b| Loss::of(&b.action)) {
                Some(loss) => Mark::Red(loss.mark(t)),
                None => Mark::Green(t.t("plan.mark.empty")),
            },
            None if why == "system_outside" => Mark::Off(t.t("plan.mark.only2")),
            None => Mark::Off(t.t("disk.legend.off")),
        };
        // What keeps it from being picked stands in place of its size; only
        // the first sentence, the list behind "Change" has the rest.
        let line = if card.is_none() && why != "system_outside" {
            let reason = t.t(&format!("install.reason.{why}"));
            capital(reason.split(". ").next().unwrap_or_default())
        } else {
            [disk_cards::kind_shown(d), d.size.clone()]
                .into_iter()
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
                .join(" \u{b7} ")
        };
        Some(ManualRow {
            name: named(t, disks, d).short,
            line,
            mark,
            enabled: card.is_some(),
            on,
            drive: Drive::of_disk(d),
            system: System::on_disk(d),
            disk: Some(d.name.clone()),
        })
    }
}

/// The archive on `disk`, wherever ALP-OS runs.
fn archive_any(disks: &[Disk], disk: &str) -> Option<Card> {
    card_in(disk_cards::cards_for(disks, Page::FullArchive, None), disk)
        .or_else(|| archive_card(disks, &Os::Stick, disk))
}

/// Why a disk cannot be picked: the reason key of its greyed card.
fn why_not(disks: &[Disk], slot: Slot, m: &Manual, d: &Disk) -> String {
    if slot == Slot::System && d.internal != Some(true) {
        return "system_outside".into();
    }
    let cards = match (slot, &m.system) {
        (Slot::System, _) => disk_cards::cards_for(disks, Page::FullSystem, None),
        (Slot::Archive, Some(Os::Disk(s))) => {
            disk_cards::cards_for(disks, Page::FullArchive, Some(s))
        }
        (Slot::Archive, _) => match way_of(d) {
            Some(way) => disk_cards::stick_cards(disks, way),
            None => disk_cards::cards_for(disks, Page::FullArchive, None),
        },
    };
    cards
        .locked
        .iter()
        .find(|c| c.disk == d.name)
        .and_then(|c| c.locked.clone())
        .or_else(|| d.reason.as_ref().map(|r| r.0.clone()))
        .filter(|k| !k.is_empty())
        .unwrap_or_else(|| "not_usable".into())
}

/// The plan as the stick's setup takes it; `None` for an installation, or
/// when the disks changed.
pub fn stick_pick(disks: &[Disk], p: &Plan) -> Option<StickPick> {
    if p.os != Os::Stick || p.second.is_some() {
        return None;
    }
    let way = way_of(disks.iter().find(|d| d.name == p.archive)?)?;
    let action = archive_card(disks, &p.os, &p.archive)?
        .buttons
        .first()?
        .action
        .clone();
    disk_cards::stick_pick(disks, way, &p.archive, &action)
}

/// The `install/plan` body of an installation; `None` when ALP-OS stays on
/// the stick, or when the disks changed.
pub fn full_body(disks: &[Disk], p: &Plan) -> Option<Value> {
    let Os::Disk(system) = &p.os else {
        return None;
    };
    if !possible(disks, p) {
        return None;
    }
    let mut data = vec![p.archive.clone()];
    data.extend(p.second.iter().map(|(n, _)| n.clone()));
    // alpd knows the disks of the archive that is open.
    let mut body = match p.keep {
        true => json!({"system": system, "keep_archive": true}),
        false => json!({"system": system, "data": data}),
    };
    let (mut os, mut old) = (Vec::new(), Vec::new());
    for (what, c) in erased(disks, p) {
        let page = match what {
            For::System => Page::FullSystem,
            For::Archive | For::Second => Page::FullArchive,
        };
        let pick = disk_cards::picked(page, &c.disk, &c.buttons.first()?.action)?;
        os.extend(pick.delete_os);
        old.extend(pick.destroy);
    }
    for (key, list) in [("delete_os", os), ("destroy_archive", old)] {
        if !list.is_empty() {
            body[key] = json!(list);
        }
    }
    if p.second.as_ref().is_some_and(|(_, all)| *all) {
        body["space"] = json!("all");
    }
    Some(body)
}

/// The plan's disks without those that are kept.
fn erased(disks: &[Disk], p: &Plan) -> Vec<(For, Card)> {
    let mut all = places(disks, p);
    all.retain(|(what, _)| !p.keep || *what == For::System);
    all
}

/// Does alpd's plan erase exactly the disks of this one, as the pages showed
/// them, each either empty or agreed to, and keep the whole archive that is
/// open?
pub fn full_checked(
    disks: &[Disk],
    p: &Plan,
    agreed: &Agreed,
    answer: &install::Plan,
) -> Option<Vec<String>> {
    let all = erased(disks, p);
    let names: Vec<String> = all.iter().map(|(_, c)| c.disk.clone()).collect();
    let yes: Vec<String> = all
        .iter()
        .filter(|(_, c)| agreed.holds(c))
        .map(|(_, c)| c.disk.clone())
        .collect();
    let same =
        answer.erases.len() == names.len() && answer.erases.iter().all(|(n, ..)| names.contains(n));
    let kept_as_said = p.second.as_ref().is_none_or(|(_, all_space)| {
        let want = if *all_space { "single" } else { "raid1" };
        answer.data_profile == want
    });
    let kept: Vec<&String> = match p.keep {
        true => own(disks).map(|d| &d.name).collect(),
        false => Vec::new(),
    };
    let keeps =
        answer.reopen.len() == kept.len() && answer.reopen.iter().all(|n| kept.contains(&n));
    (same
        && keeps
        && kept_as_said
        && ask_for(disks, p, agreed).is_none()
        && install::plan_was_agreed(answer, disks, &yes))
    .then(|| answer.erases.iter().map(|(n, ..)| n.clone()).collect())
}

pub mod advice;
pub mod flow;
pub mod spots;

#[cfg(test)]
mod tests;
