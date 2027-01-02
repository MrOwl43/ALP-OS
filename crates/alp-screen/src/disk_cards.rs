// SPDX-License-Identifier: AGPL-3.0-or-later
//! The 0.3 disk cards (clickable demo 0.27, "Install ALP-OS" and "Where
//! your ALP-Archive will be created?"): what each card shows and which
//! button it has, from the disk rules alpd sends (`offers`). Pure, so the
//! rules for what may be deleted are tested here; `install.rs` draws it.
//!
//! The button never deletes: `delete` and `destroy` open the delete
//! wizard ([`crate::delete_wizard`]) with the action as alpd sent it.

mod sample;
mod stick;
#[cfg(test)]
mod tests;

use serde_json::Value;

use crate::drive_icons::{Drive, Kind, System};
use crate::model::install::Disk;

pub use sample::{sample, sample_state};
pub use stick::*;

/// Which setup page the cards are for (alpd's `offers` keys).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// Step 1 of a full installation: the disk for ALP-OS.
    FullSystem,
    /// Step 2 of a full installation: the disk for the archive.
    FullArchive,
    /// Run from the USB stick: the disk for the archive.
    LiveArchive,
    /// ALP-OS Live Portable: a folder on a disk.
    Portable,
    Restore,
    /// Settings: a second disk for the archive (ADR 0058).
    SecondDisk,
}

impl Page {
    pub fn key(self) -> &'static str {
        match self {
            Page::FullSystem => "full_system",
            Page::FullArchive => "full_archive",
            Page::LiveArchive => "live_archive",
            Page::Portable => "portable",
            Page::Restore => "restore",
            Page::SecondDisk => "full_archive",
        }
    }
}

/// A small coloured label on a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chip {
    Recommended,
    /// The disk of the answer so far.
    YourChoice,
    Empty,
    FilesFound,
    /// Encrypted by another system: nobody can say what is in it.
    Encrypted,
    Has(System),
    /// An ALP-OS that does not run now, with any archive beside it.
    HasAlpOs,
    OldArchive,
    NotAvailable,
}

impl Chip {
    /// Demo 0.27 wording.
    pub fn text(self) -> String {
        match self {
            Chip::Has(System::MacOs) => return "macOS Found".into(),
            Chip::Has(System::Other) => return "Has an operating system".into(),
            Chip::Has(os) => return format!("Has {}", os.name()),
            Chip::Recommended => "RECOMMENDED",
            Chip::YourChoice => "YOUR CHOICE",
            Chip::Empty => "Empty",
            Chip::FilesFound => "Files Found",
            Chip::Encrypted => "Encrypted",
            Chip::HasAlpOs => "Has ALP-OS",
            Chip::OldArchive => "ALP-ARCHIVE",
            Chip::NotAvailable => "Not available",
        }
        .into()
    }

    /// The system that goes when the disk is used.
    pub fn system_name(self) -> Option<&'static str> {
        match self {
            Chip::Has(os) => Some(os.name()),
            Chip::HasAlpOs => Some("ALP-OS"),
            _ => None,
        }
    }

    /// A system is on the disk: the card has the warning edge.
    pub fn system(self) -> bool {
        matches!(self, Chip::Has(_) | Chip::HasAlpOs)
    }
}

/// The colour of a card's button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Blue: nothing is deleted.
    Plain,
    /// Red: opens the delete wizard.
    Delete,
    /// Yellow: restore an old archive.
    Restore,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Button {
    pub label: String,
    /// The "?" next to it.
    pub help: &'static str,
    pub tone: Tone,
    /// The action as alpd sent it (`do`, `loss`, `confirm`).
    pub action: Value,
}

impl Button {
    /// Opens the delete wizard first.
    pub fn deletes(&self) -> bool {
        self.tone == Tone::Delete
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub disk: String,
    /// The very disk behind that name: its number of this plug-in and size.
    pub which: (String, u64),
    pub title: String,
    /// Its name in a sentence that says what is deleted, with the size:
    /// "WD Elements (4 TB)", "the internal disk (512 GB)".
    pub said: String,
    /// `SSD`, `HDD`, `USB` (any disk on USB), `Card` or empty: what the
    /// advice goes by.
    pub kind: String,
    /// The word under its name: what is in the USB case, where it says so.
    pub kind_shown: String,
    /// What it is, for its picture.
    pub drive: Drive,
    /// The system on it, also where a page does not offer it.
    pub system: Option<System>,
    pub size: String,
    pub chips: Vec<Chip>,
    pub buttons: Vec<Button>,
    /// Shown greyed with this reason key (`holds_windows`, ...).
    pub locked: Option<String>,
    /// An old archive: whether it is encrypted (`None` for other disks).
    pub encrypted: Option<bool>,
    /// May be one of two disks ([`Disk::for_copy`]).
    pub for_copy: bool,
    /// An old archive that may have its other half on the disk chosen for
    /// ALP-OS: no "Restore", and the page says why.
    pub half: bool,
    /// One disk of an old archive of several: the warning says so.
    pub archive_line: Option<String>,
}

impl Card {
    /// A system is on it that goes when the disk is used.
    pub fn holds_system(&self) -> bool {
        self.chips.iter().any(|c| c.system())
    }

    /// The two lines beside its picture. An old archive is that first, then
    /// the disk it is on.
    pub fn names(&self) -> (String, String) {
        if !self.chips.contains(&Chip::OldArchive) {
            return (self.title.clone(), self.kind_shown.clone());
        }
        let kind = Some(&self.kind_shown).filter(|k| !k.is_empty());
        let on = [Some(&self.title), kind].into_iter().flatten();
        let on: Vec<&str> = on.map(String::as_str).collect();
        ("ALP-Archive".into(), on.join(" \u{b7} "))
    }
}

/// The cards of one page, in the demo's groups.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cards {
    /// "ALP-Archive found. Restore it?"
    pub old_archives: Vec<Card>,
    /// "Hard disks you can install on" / "Hard disks you can use".
    pub disks: Vec<Card>,
    /// Greyed, with their reason (the start stick, a disk with Windows on
    /// a page that may not delete it, ...).
    pub locked: Vec<Card>,
}

impl Cards {
    pub fn all_mut(&mut self) -> impl Iterator<Item = &mut Card> {
        [&mut self.old_archives, &mut self.disks, &mut self.locked]
            .into_iter()
            .flatten()
    }

    /// Every disk here is greyed.
    pub fn only_locked(&self) -> bool {
        self.old_archives.is_empty() && self.disks.is_empty()
    }

    /// The archive this ALP-OS has open is on one of these disks.
    pub fn keeps_archive(&self) -> bool {
        let own = |c: &Card| c.locked.as_deref() == Some("this_archive");
        self.locked.iter().any(own)
    }

    /// That archive is on a disk inside this computer.
    pub fn keeps_archive_inside(&self) -> bool {
        let own = |c: &Card| c.locked.as_deref() == Some("this_archive") && !c.drive.outside;
        self.locked.iter().any(own)
    }

    /// No disk to choose from, and none to say why not: only ALP-OS's own
    /// is there. `restore`: the page that offers old archives alone.
    pub fn nothing(&self, restore: bool) -> bool {
        let own = |c: &Card| {
            matches!(
                c.locked.as_deref(),
                Some("start_stick" | "chosen_for_system")
            )
        };
        self.only_locked() && (restore || self.locked.iter().all(own))
    }
}

impl Cards {
    /// Marks the disk of the answer so far and puts it first. From then on
    /// no other is recommended.
    pub fn choose(&mut self, disk: &str) {
        let Some(at) = self.disks.iter().position(|c| c.disk == disk) else {
            return;
        };
        for c in &mut self.disks {
            c.chips.retain(|ch| *ch != Chip::Recommended);
        }
        let mut c = self.disks.remove(at);
        c.chips.insert(0, Chip::YourChoice);
        self.disks.insert(0, c);
    }

    /// The disk inside this computer that runs its own system and stays as
    /// it is while ALP-OS runs from the stick. Taken out of the greyed ones.
    pub fn take_protected(&mut self) -> Vec<Card> {
        let (stays, rest) = std::mem::take(&mut self.locked)
            .into_iter()
            .partition(|c: &Card| c.locked.as_deref() == Some(LIVE_INTERNAL) && c.system.is_some());
        self.locked = rest;
        stays
    }

    /// Without "Restore": where an old archive can only make room for a new
    /// one.
    pub fn only_new(&mut self) {
        for c in self.old_archives.iter_mut().chain(&mut self.disks) {
            c.buttons.retain(|b| b.action["do"] != "restore");
        }
        self.disks.append(&mut self.old_archives);
        self.disks.retain(|c| !c.buttons.is_empty());
    }
}

fn os_name(loss: &str) -> &'static str {
    match loss {
        "alp_os" => "the old ALP-OS",
        "files" => "files",
        _ => System::parse(loss).map_or("everything", System::name),
    }
}

fn button(page: Page, a: &Value) -> Option<Button> {
    let system = page == Page::FullSystem;
    let plain = |label: &str, help| Button {
        label: label.into(),
        help,
        tone: Tone::Plain,
        action: a.clone(),
    };
    Some(match a["do"].as_str()? {
        "use" => plain(
            if system {
                "Use for ALP-OS"
            } else {
                "Use for ALP-Archive"
            },
            "This hard disk is empty, so nothing will be deleted.",
        ),
        "folder" => plain(
            "Use as a files folder",
            "Nothing is deleted. Your files stay, and devices copy new files into a folder. Not encrypted.",
        ),
        "restore" => Button {
            label: "Restore ALP-Archive".into(),
            help: "Brings back your old archive and settings. Nothing is deleted.",
            tone: Tone::Restore,
            action: a.clone(),
        },
        "delete" => {
            let what = os_name(a["loss"].as_str().unwrap_or(""));
            Button {
                label: if system {
                    format!("Delete {what} and install ALP-OS")
                } else {
                    format!("Delete {what} and use")
                },
                help: if system {
                    "Deletes everything on this hard disk so ALP-OS can be installed. We will ask you to confirm."
                } else {
                    "Deletes everything on this hard disk so it can keep your archive. We will ask you to confirm."
                },
                tone: Tone::Delete,
                action: a.clone(),
            }
        }
        "destroy" => Button {
            label: if system {
                "Destroy ALP-Archive and install ALP-OS"
            } else {
                "Destroy ALP-Archive"
            }
            .into(),
            help: if system {
                "Destroys the old ALP-Archive on this hard disk so ALP-OS can be installed. We will ask you to confirm."
            } else {
                "Destroys the old ALP-Archive so you can use this hard disk for a new one. We will ask you to confirm."
            },
            tone: Tone::Delete,
            action: a.clone(),
        },
        _ => return None,
    })
}

fn chips(d: &Disk, page: Page) -> Vec<Chip> {
    let o = &d.offers[page.key()];
    let caution = o["caution"].as_str();
    let acts = d.actions(page.key());
    let does = |x: &str| acts.iter().any(|a| a["do"] == x);
    let loss = acts.iter().find_map(|a| a["loss"].as_str());
    if o["group"] == "old_archives" || d.reopenable {
        return vec![Chip::OldArchive];
    }
    // The stick and the disk chosen for ALP-OS: their reason only.
    if matches!(o["why"].as_str(), Some("start_stick" | "chosen_for_system")) {
        return Vec::new();
    }
    let holds = o["why"].as_str().and_then(|w| w.strip_prefix("holds_"));
    if let Some(os) = [holds, caution, loss]
        .into_iter()
        .flatten()
        .find_map(System::parse)
    {
        return vec![Chip::Has(os)];
    }
    match loss {
        Some("alp_os") => vec![Chip::HasAlpOs],
        Some("encrypted") => vec![Chip::Encrypted],
        _ if does("use") => vec![Chip::Empty],
        _ if d.contents.is_empty() && o["show"] == "locked" => vec![Chip::NotAvailable],
        _ if d.contents.is_empty() => vec![Chip::Empty],
        _ => vec![Chip::FilesFound],
    }
}

/// The word for a disk's kind, as its card shows it.
pub fn kind_shown(d: &Disk) -> String {
    kind_word(match d.kind.as_str() {
        _ if d.usb_ssd => "ssd",
        "usb" if d.usb_turns => "hdd",
        k => k,
    })
}

fn kind_word(kind: &str) -> String {
    match kind {
        "ssd" => "SSD".into(),
        "hdd" => "HDD".into(),
        "usb" => "USB".into(),
        "card" => "Card".into(),
        _ => String::new(),
    }
}

/// The cards of `page`. The recommended card: for ALP-OS the first empty
/// SSD, for the archive the first empty hard disk (owner 2026-11-25: the
/// archive is best kept on a hard disk), else the first empty disk.
pub fn cards(disks: &[Disk], page: Page) -> Cards {
    let mut out = plain_cards(disks, page);
    recommend(&mut out, page);
    out
}

/// The card of one disk.
pub fn card(d: &Disk, page: Page) -> Card {
    let title = if d.model.is_empty() {
        d.name.clone()
    } else {
        d.model.clone()
    };
    let locked = d.locked_why(page.key()).map(str::to_string);
    // A reader with nothing in it: no disk, so no size either.
    let slot = locked.as_deref() == Some("no_medium");
    Card {
        disk: d.name.clone(),
        which: (d.plugged.clone(), d.size_bytes),
        said: format!("{title} ({})", d.size),
        title,
        kind: kind_word(&d.kind),
        kind_shown: kind_shown(d),
        drive: match slot {
            true => Drive::new(Kind::Card, true),
            false => Drive::of_disk(d),
        },
        system: System::on_disk(d),
        for_copy: d.for_copy(),
        size: if slot { String::new() } else { d.size.clone() },
        chips: chips(d, page),
        buttons: d
            .actions(page.key())
            .into_iter()
            .filter_map(|a| button(page, a))
            .collect(),
        locked,
        encrypted: chips(d, page)
            .contains(&Chip::OldArchive)
            .then_some(d.old_encrypted),
        half: false,
        archive_line: d.archive_line.clone(),
    }
}

/// The cards in the order of the scan, none recommended yet.
fn plain_cards(disks: &[Disk], page: Page) -> Cards {
    let mut out = Cards::default();
    for d in disks {
        if d.offers.is_null() || d.hidden(page.key()) {
            continue;
        }
        let card = card(d, page);
        if card.locked.is_some() || card.buttons.is_empty() {
            out.locked.push(card);
        } else if d.offers[page.key()]["group"] == "old_archives" {
            out.old_archives.push(card);
        } else {
            out.disks.push(card);
        }
    }
    out
}

/// The recommended card comes first (demo 0.27).
fn recommend(out: &mut Cards, page: Page) {
    let empty = |c: &Card| c.chips == [Chip::Empty];
    let best = if page == Page::FullSystem {
        "SSD"
    } else {
        "HDD"
    };
    let pick = out
        .disks
        .iter()
        .position(|c| empty(c) && c.kind == best)
        .or_else(|| out.disks.iter().position(empty));
    if let Some(i) = pick {
        let mut c = out.disks.remove(i);
        c.chips.insert(0, Chip::Recommended);
        out.disks.insert(0, c);
    }
}

/// The cards of an archive page in the real setup: the disk chosen for
/// ALP-OS in step 1 is greyed ("already chosen for ALP-OS"; alp-installer
/// lists the disks before step 1, so it cannot say so itself), and
/// actions the installer would refuse are left out.
pub fn cards_for(disks: &[Disk], page: Page, system: Option<&str>) -> Cards {
    let mut list = disks.to_vec();
    if page != Page::FullSystem {
        for d in list.iter_mut().filter(|d| Some(d.name.as_str()) == system) {
            if !d.offers.is_null() && !d.hidden(page.key()) {
                d.offers[page.key()] =
                    serde_json::json!({"show": "locked", "why": "chosen_for_system"});
            }
        }
    }
    let mut out = plain_cards(&list, page);
    let by_name = |n: &str| list.iter().find(|d| d.name == n);
    for c in out.old_archives.iter_mut().chain(out.disks.iter_mut()) {
        let d = by_name(&c.disk);
        c.buttons
            .retain(|b| d.is_some_and(|d| installer_takes(d, page, &b.action)));
    }
    // Erasing one disk of an old archive of two takes what its other disk
    // needs, so that one is not offered to restore; it can still be used.
    let half = |c: &Card| {
        page != Page::FullSystem
            && system.is_some_and(|s| {
                by_name(&c.disk).is_some_and(|d| d.same_archive.iter().any(|o| o == s))
            })
    };
    let (halves, whole): (Vec<Card>, Vec<Card>) = out.old_archives.into_iter().partition(half);
    out.old_archives = whole;
    for mut c in halves {
        c.buttons.retain(|b| b.action["do"] != "restore");
        c.half = true;
        out.disks.push(c);
    }
    // A card left without a button is greyed with the scan's reason.
    let with = |c: &Card| !c.buttons.is_empty();
    let (keep, mut gone): (Vec<Card>, Vec<Card>) = out.disks.into_iter().partition(with);
    out.disks = keep;
    let (keep, old): (Vec<Card>, Vec<Card>) = out.old_archives.into_iter().partition(with);
    out.old_archives = keep;
    gone.extend(old);
    for mut c in gone {
        c.locked = by_name(&c.disk)
            .and_then(|d| d.reason.as_ref().map(|r| r.0.clone()))
            .filter(|k| !k.is_empty())
            .or_else(|| Some("not_usable".into()));
        out.locked.push(c);
    }
    // Only now: what cannot be used is never the one recommended.
    recommend(&mut out, page);
    out
}

/// The red button that deletes Windows, macOS or an old ALP-OS: the request
/// names the disk for it (`delete_os`, `os_erase`).
pub fn deletes_system(action: &Value) -> bool {
    action["do"] == "delete"
        && matches!(
            action["loss"].as_str(),
            Some("windows" | "macos" | "alp_os")
        )
}

/// Whether alp-installer accepts this pick (the disk rules offer by what
/// was found on a disk; the installer also checks its size, its kind and
/// what it can open): the disk can hold ALP-OS or the archive, a system
/// on it may be deleted ([`deletes_system`]), or it is an old
/// archive to open again. A pick it would refuse is not offered, so no
/// one goes through the delete screens for nothing.
fn installer_takes(d: &Disk, page: Page, action: &Value) -> bool {
    let os_delete = deletes_system(action);
    match (page, action["do"].as_str()) {
        (Page::FullSystem, Some("use" | "delete")) => d.can_be_system || os_delete,
        (_, Some("restore" | "destroy")) => d.reopenable,
        (_, Some("use" | "delete")) => d.can_be_data || os_delete,
        _ => true,
    }
}

/// "Add a second hard disk?" (demo 0.28, full install only): the other
/// disks the archive could also use, inside or a hard disk or SSD on USB
/// (owner 2026-12-30), the empty ones first. One that is not empty has a red
/// button and goes through the delete wizard like the first disk. Never a USB
/// stick, the first archive disk or the disk chosen for ALP-OS.
pub fn second_disks(disks: &[Disk], first: &str, system: Option<&str>) -> Vec<Card> {
    if !disks.iter().any(|d| d.name == first && d.for_copy()) {
        return Vec::new();
    }
    second_ones(cards_for(disks, Page::FullArchive, system), first)
}

/// The cards a new archive can be made on, but `first`: each with the one
/// button that makes it, an old archive never to open again here.
fn second_ones(cards: Cards, first: &str) -> Vec<Card> {
    let mut v: Vec<Card> = cards
        .disks
        .into_iter()
        .chain(cards.old_archives)
        .filter(|c| c.disk != first && c.for_copy)
        .filter_map(|mut c| {
            c.chips.retain(|ch| *ch != Chip::Recommended);
            c.buttons
                .retain(|b| matches!(b.action["do"].as_str(), Some("use" | "delete" | "destroy")));
            (!c.buttons.is_empty()).then_some(c)
        })
        .collect();
    v.sort_by_key(|c| c.buttons[0].deletes());
    v
}

/// What a card's button asks the installer for, as alpd's
/// `install/plan` body names it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Picked {
    /// The disk for ALP-OS (step 1 of a full install).
    pub system: Option<String>,
    /// The disk the archive is created on.
    pub data: Option<String>,
    /// An old archive to open again (never erased).
    pub reopen: Option<String>,
    /// The disk whose Windows, macOS or old ALP-OS the person confirmed deleting in
    /// the wizard (`delete_os`; alp-installer refuses it for any other
    /// disk or page).
    pub delete_os: Option<String>,
    /// The disk whose old ALP-Archive the person confirmed destroying in
    /// the wizard; ALP-OS or the new archive is made on it.
    pub destroy: Option<String>,
}

/// The pick of `action` on `disk` (after the delete wizard, for a red
/// button). `None` for an action the setup does not carry out here.
pub fn picked(page: Page, disk: &str, action: &Value) -> Option<Picked> {
    let d = Some(disk.to_string());
    let delete_os = deletes_system(action).then(|| disk.to_string());
    Some(match (page, action["do"].as_str()?) {
        (Page::FullSystem, "use" | "delete") => Picked {
            system: d,
            delete_os,
            ..Picked::default()
        },
        // Destroying: ALP-OS or the new archive is made on that very disk.
        (Page::FullSystem, "destroy") => Picked {
            system: d.clone(),
            destroy: d,
            ..Picked::default()
        },
        (Page::FullArchive | Page::LiveArchive, "use" | "delete") => Picked {
            data: d,
            delete_os,
            ..Picked::default()
        },
        (Page::FullArchive | Page::LiveArchive, "destroy") => Picked {
            data: d.clone(),
            destroy: d,
            ..Picked::default()
        },
        (Page::FullArchive | Page::LiveArchive | Page::Restore, "restore") => Picked {
            reopen: d,
            ..Picked::default()
        },
        _ => return None,
    })
}
