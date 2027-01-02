// SPDX-License-Identifier: AGPL-3.0-or-later
//! The 0.3 disk cards (clickable demo 0.27, "Install ALP-OS" and "Where
//! your ALP-Archive will be created?"): what each card shows and which
//! button it has, from the disk rules alpd sends (`offers`). Pure, so the
//! rules for what may be deleted are tested here; `install.rs` draws it.
//!
//! The button never deletes: `delete` and `destroy` open the delete
//! wizard ([`crate::delete_wizard`]) with the action as alpd sent it.

use serde_json::Value;

use crate::drive_icons::Drive;
use crate::model::install::Disk;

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
    Empty,
    FilesFound,
    /// Encrypted by another system: nobody can say what is in it.
    Encrypted,
    HasWindows,
    HasMacOs,
    /// An ALP-OS that does not run now, with any archive beside it.
    HasAlpOs,
    OldArchive,
    NotAvailable,
}

impl Chip {
    /// Demo 0.27 wording.
    pub fn text(self) -> &'static str {
        match self {
            Chip::Recommended => "RECOMMENDED",
            Chip::Empty => "Empty",
            Chip::FilesFound => "Files Found",
            Chip::Encrypted => "Encrypted",
            Chip::HasWindows => "Has Windows",
            Chip::HasMacOs => "macOS Found",
            Chip::HasAlpOs => "Has ALP-OS",
            Chip::OldArchive => "ALP-ARCHIVE",
            Chip::NotAvailable => "Not available",
        }
    }

    /// A system is on the disk: the card has the warning edge.
    pub fn system(self) -> bool {
        matches!(self, Chip::HasWindows | Chip::HasMacOs | Chip::HasAlpOs)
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
    /// `SSD`, `HDD`, `USB` (any disk on USB), `Card` or empty: what the
    /// advice goes by.
    pub kind: String,
    /// The word under its name: what is in the USB case, where it says so.
    pub kind_shown: String,
    /// What it is, for its picture.
    pub drive: Drive,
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

fn os_name(loss: &str) -> &'static str {
    match loss {
        "macos" => "macOS",
        "windows" => "Windows",
        "alp_os" => "the old ALP-OS",
        "encrypted" => "everything",
        _ => "files",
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
    match o["why"].as_str() {
        Some("holds_windows") => return vec![Chip::HasWindows],
        Some("holds_macos") => return vec![Chip::HasMacOs],
        // The stick and the disk chosen for ALP-OS: their reason only.
        Some("start_stick" | "chosen_for_system") => return Vec::new(),
        _ => {}
    }
    match (caution, loss) {
        (Some("windows"), _) | (_, Some("windows")) => vec![Chip::HasWindows],
        (Some("macos"), _) | (_, Some("macos")) => vec![Chip::HasMacOs],
        (_, Some("alp_os")) => vec![Chip::HasAlpOs],
        (_, Some("encrypted")) => vec![Chip::Encrypted],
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
        "usb" if d.usb_drive => "hdd",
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

/// The cards in the order of the scan, none recommended yet.
fn plain_cards(disks: &[Disk], page: Page) -> Cards {
    let mut out = Cards::default();
    for d in disks {
        if d.offers.is_null() || d.hidden(page.key()) {
            continue;
        }
        let card = Card {
            disk: d.name.clone(),
            which: (d.plugged.clone(), d.size_bytes),
            title: if d.model.is_empty() {
                d.name.clone()
            } else {
                d.model.clone()
            },
            kind: kind_word(&d.kind),
            kind_shown: kind_shown(d),
            drive: Drive::of_disk(d),
            for_copy: d.for_copy(),
            size: d.size.clone(),
            chips: chips(d, page),
            buttons: d
                .actions(page.key())
                .into_iter()
                .filter_map(|a| button(page, a))
                .collect(),
            locked: d.locked_why(page.key()).map(str::to_string),
            encrypted: chips(d, page)
                .contains(&Chip::OldArchive)
                .then_some(d.old_encrypted),
            half: false,
            archive_line: d.archive_line.clone(),
        };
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

/// The same question while ALP-OS runs from the USB stick: the other disks
/// of this way (plugged in, or inside for "Keep ALP-Archive inside this
/// computer"), never a memory stick or card. Asked only where the person set
/// it up by hand or let "Find the best option" help (owner, 2026-12-22).
pub fn stick_second_disks(disks: &[Disk], way: StickWay, first: &str) -> Vec<Card> {
    let Some(one) = disks.iter().find(|d| d.name == first) else {
        return Vec::new();
    };
    if way == StickWay::Restore || !one.for_copy() {
        return Vec::new();
    }
    // Both inside or both outside: the installer is told one of them. The
    // first disk is erased: a Windows on it is no risk to the second.
    let rest: Vec<Disk> = disks.iter().filter(|d| d.name != first).cloned().collect();
    let place = |n: &str| rest.iter().find(|d| d.name == n).and_then(|d| d.internal);
    second_ones(stick_cards(&rest, way), first)
        .into_iter()
        .filter(|c| one.internal.is_some() && place(&c.disk) == one.internal)
        .collect()
}

/// Can this way of running from the stick use two disks at all?
pub fn stick_has_two(disks: &[Disk]) -> bool {
    [StickWay::Live, StickWay::Internal].iter().any(|w| {
        second_ones(stick_cards(disks, *w), "")
            .iter()
            .any(|c| !stick_second_disks(disks, *w, &c.disk).is_empty())
    })
}

/// `name` when it is still the disk it was before a Refresh: the same model,
/// exact size and contents, and still one the archive can use.
pub fn still_there(before: &[Disk], now: &[Disk], name: Option<&String>) -> Option<String> {
    let find = |l: &[Disk]| l.iter().find(|d| Some(&d.name) == name).cloned();
    let (a, b) = (find(before)?, find(now)?);
    (a.model == b.model
        && a.size_bytes == b.size_bytes
        && a.contents == b.contents
        && a.offers == b.offers
        && a.can_be_data == b.can_be_data)
        .then_some(b.name)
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

/// The ways of the stick's setup whose archive disk is picked on cards
/// (0.3 "How do you want to set up ALP-OS and Archive?"). ALP-OS Live
/// Portable keeps the Where page's folder list (it never deletes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StickWay {
    /// ALP-OS Live Archive: the archive on a disk plugged in from outside.
    Live,
    /// "Keep ALP-Archive inside this computer" (scenario C): the archive on
    /// the computer's own disk, which then starts only with the stick.
    Internal,
    /// Restore an old ALP-Archive.
    Restore,
}

impl StickWay {
    pub fn page(self) -> Page {
        match self {
            StickWay::Restore => Page::Restore,
            StickWay::Live | StickWay::Internal => Page::LiveArchive,
        }
    }
}

/// Greyed on ALP-OS Live Archive: a disk inside the computer (demo 0.28:
/// "Not used when you run from the USB stick"; the owner allows deleting
/// it only in scenario C). Also a disk alpd cannot place (fail closed).
pub const LIVE_INTERNAL: &str = "live_internal";
/// Greyed on "Keep ALP-Archive inside this computer": a disk plugged in
/// from outside (that is ALP-OS Live Archive), or one alpd cannot place.
pub const C_EXTERNAL: &str = "c_external";
/// Greyed on "Keep ALP-Archive inside this computer": another disk inside
/// holds Windows or macOS (ADR 0046: Windows' Fast Startup can undo or
/// damage what is written to the computer's other disks).
pub const OWN_DISKS_RISK: &str = "own_disks_risk";
/// Was greyed on the stick before ADR 0041 was built (an encrypted old
/// archive). Since 0.3 it is restored from the stick too: the stick's
/// index is then encrypted with the ALP-OS Password ([`StickPick::encrypted`]),
/// and the archive opens with the old password or the 12 words. Kept as a
/// text key for older alpd answers.
pub const RESTORE_ENCRYPTED: &str = "restore_encrypted";

/// Windows or macOS on the disk, as alpd's disk rules say on any page.
fn holds_desktop_os(d: &Disk) -> bool {
    let os = |v: &Value| matches!(v.as_str(), Some("windows" | "macos"));
    d.offers.as_object().is_some_and(|pages| {
        pages.values().any(|o| {
            os(&o["caution"])
                || matches!(o["why"].as_str(), Some("holds_windows" | "holds_macos"))
                || o["actions"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|x| os(&x["loss"])))
        })
    })
}

/// The cards of a stick way: alpd's `live_archive` (or `restore`) rules,
/// narrowed to that way's disks, with [`cards_for`]'s installer checks.
pub fn stick_cards(disks: &[Disk], way: StickWay) -> Cards {
    let page = way.page();
    let key = page.key();
    let inside = |d: &Disk| d.internal == Some(true);
    let os_inside: Vec<&str> = disks
        .iter()
        .filter(|d| inside(d) && holds_desktop_os(d))
        .map(|d| d.name.as_str())
        .collect();
    let mut list = disks.to_vec();
    for d in list.iter_mut() {
        if d.offers.is_null() || d.hidden(key) || d.locked_why(key).is_some() {
            continue;
        }
        let why = {
            match way {
                StickWay::Live if d.internal != Some(false) => Some(LIVE_INTERNAL),
                StickWay::Internal if !inside(d) => Some(C_EXTERNAL),
                StickWay::Internal if os_inside.iter().any(|n| *n != d.name) => {
                    Some(OWN_DISKS_RISK)
                }
                _ => None,
            }
        };
        if d.reopenable {
            // An archive on two disks: either of its cards opens both. It can
            // be destroyed on the disks of this way, and on every disk inside
            // this computer (owner 2026-12-30): Windows cannot open an
            // archive, so it does not write to one. Never on a disk alpd
            // cannot place.
            let destroy = match way {
                StickWay::Live => d.internal.is_some(),
                StickWay::Internal => inside(d),
                StickWay::Restore => true,
            };
            if !destroy && let Some(a) = d.offers[key]["actions"].as_array_mut() {
                a.retain(|a| a["do"] != "destroy");
            }
        } else if let Some(why) = why {
            d.offers[key] = serde_json::json!({"show": "locked", "why": why});
        }
    }
    cards_for(&list, page, None)
}

/// Greyed once the password is saved: what the disk would need is the other
/// kind of setup (a restore instead of a new archive, encrypted or not).
pub const OTHER_KIND: &str = "other_kind";

/// The disks as a setup whose password is saved may still use them. `reopen`:
/// a restore was picked (or a new archive), `encrypted`: how the saved setup
/// is protected; `None`: not settled. A button that would need the other
/// kind goes, and a card without any left is greyed with the reason.
pub fn same_kind(
    disks: &[Disk],
    way: StickWay,
    reopen: Option<bool>,
    encrypted: Option<bool>,
) -> Vec<Disk> {
    let key = way.page().key();
    let mut list = disks.to_vec();
    for d in &mut list {
        if d.offers.is_null() || d.hidden(key) || d.locked_why(key).is_some() {
            continue;
        }
        let old_encrypted = d.old_encrypted;
        let fits = |a: &Value| {
            let restore = a["do"].as_str() == Some("restore");
            reopen.is_none_or(|k| k == restore)
                && (!restore || encrypted.is_none_or(|e| e == old_encrypted))
        };
        let actions = d.offers.get_mut(key).and_then(|o| o.get_mut("actions"));
        let Some(actions) = actions.and_then(Value::as_array_mut) else {
            continue;
        };
        actions.retain(fits);
        if actions.is_empty() {
            d.offers[key] = serde_json::json!({"show": "locked", "why": OTHER_KIND});
        }
    }
    list
}

/// A card's answer in the stick's setup, before the password is sent: the
/// disk is erased and prepared (or opened again) only after "Ready to set
/// up". Any delete was confirmed in the delete wizard on the card, so that
/// page asks nothing more (owner 2026-12-15: nothing after Ready).
#[derive(Clone, PartialEq)]
pub struct StickPick {
    /// The disk as the card showed it: the fresh plan must name the same
    /// disk with the same contents ([`crate::model::install::plan_erases`]).
    pub disk: crate::model::place::Erasable,
    /// The card's title, for "Ready to set up".
    pub title: String,
    /// An old archive opened again (never erased).
    pub reopen: bool,
    /// The disks of it with Windows or macOS, deleting confirmed in the
    /// wizard (alp-installer's `--delete-os`).
    pub delete_os: Vec<String>,
    /// Those with an old ALP-Archive, destroying confirmed in the wizard
    /// (`--destroy-archive`).
    pub destroy: Vec<String>,
    /// A disk inside the computer (scenario C).
    pub internal: bool,
    /// A restore of an encrypted old archive (ADR 0041): the stick's index
    /// is encrypted too (never the plain "console" index, which would keep
    /// the archive's key readable on the stick), and the restore page asks
    /// for the old password or the 12 words.
    pub encrypted: bool,
    /// A second disk for the archive, and its card's title.
    pub second: Option<(crate::model::place::Erasable, String)>,
    /// With a second one: the space of both, instead of a second copy.
    pub all_space: bool,
    /// A restore: the other old archive disks of its kind that are
    /// connected, and their cards' titles.
    pub other_old: Vec<(String, String)>,
    /// Those of them that hold the same archive ([`StickPick::with_old`]).
    pub rest: Vec<(String, String)>,
    /// The person said that a disk of this old archive is lost: it opens
    /// only to look and to copy out (ADR 0041).
    pub without_lost: bool,
    /// The token of the plan this pick was checked with
    /// ([`stick_plan_check`]): only a plan with the same one may erase its
    /// disks without asking again.
    pub token: String,
}

impl StickPick {
    /// Every disk of the archive, the chosen one first.
    pub fn disk_names(&self) -> Vec<String> {
        let mut v = self.old_names();
        v.extend(self.second.iter().map(|(d, _)| d.disk.clone()));
        v
    }

    /// This restore with every disk of its archive, as alpd found them
    /// (`archive/test-old`); `None` when one of them was not on the cards
    /// (the disks changed meanwhile).
    pub fn with_old(mut self, names: &[String]) -> Option<StickPick> {
        if !self.reopen || !names.contains(&self.disk.disk) {
            return None;
        }
        self.rest = names
            .iter()
            .filter(|n| **n != self.disk.disk)
            .map(|n| self.other_old.iter().find(|(o, _)| o == n).cloned())
            .collect::<Option<_>>()?;
        Some(self)
    }

    /// The disks that are opened again.
    pub fn old_names(&self) -> Vec<String> {
        std::iter::once(self.disk.disk.clone())
            .chain(self.rest.iter().map(|(n, _)| n.clone()))
            .collect()
    }

    /// This pick with the disk `name` beside it, which must be one that the
    /// page offered ([`stick_second_disks`]) with this very button.
    pub fn with_second(
        mut self,
        disks: &[Disk],
        way: StickWay,
        name: &str,
        action: &Value,
        all_space: bool,
    ) -> Option<StickPick> {
        let card = stick_second_disks(disks, way, &self.disk.disk)
            .into_iter()
            .find(|c| c.disk == name && c.buttons.iter().any(|b| b.action == *action))?;
        let d = disks.iter().find(|d| d.name == name)?;
        if self.reopen {
            return None;
        }
        let p = picked(way.page(), name, action)?;
        self.delete_os.extend(p.delete_os);
        self.destroy.extend(p.destroy);
        self.second = Some((erasable(d), card.title));
        self.all_space = all_space;
        Some(self)
    }

    /// Something is deleted on one of its disks.
    pub fn deletes(&self) -> bool {
        !self.delete_os.is_empty()
            || !self.destroy.is_empty()
            || self.disks().iter().any(|d| d.holds_files())
    }

    /// The disks that are prepared, for the plan after the password.
    pub fn disks(&self) -> Vec<crate::model::place::Erasable> {
        std::iter::once(self.disk.clone())
            .chain(self.second.iter().map(|(e, _)| e.clone()))
            .collect()
    }

    /// Their titles, for "Ready to set up".
    pub fn titles(&self) -> String {
        std::iter::once(self.title.as_str())
            .chain(self.second.iter().map(|(_, t)| t.as_str()))
            .chain(self.rest.iter().map(|(_, t)| t.as_str()))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn erasable(d: &Disk) -> crate::model::place::Erasable {
    crate::model::place::Erasable {
        disk: d.name.clone(),
        contents: d.contents.clone(),
        model: d.model.clone(),
        size_bytes: d.size_bytes,
    }
}

/// The answer of `action` on `disk` in `way`, only when that very button
/// is on that disk's card now (so a stale or forged action picks nothing).
pub fn stick_pick(disks: &[Disk], way: StickWay, disk: &str, action: &Value) -> Option<StickPick> {
    let cards = stick_cards(disks, way);
    let card = cards
        .old_archives
        .iter()
        .chain(&cards.disks)
        .find(|c| c.disk == disk)?;
    if !card.buttons.iter().any(|b| b.action == *action) {
        return None;
    }
    let p = picked(way.page(), disk, action)?;
    let d = disks.iter().find(|d| d.name == disk)?;
    let reopen = p.reopen.is_some();
    let other_old = disks
        .iter()
        .filter(|o| reopen && o.reopenable && o.name != disk)
        .filter(|o| o.old_encrypted == d.old_encrypted)
        .filter_map(|o| {
            let c = cards.old_archives.iter().find(|c| c.disk == o.name)?;
            Some((o.name.clone(), c.title.clone()))
        })
        .collect();
    Some(StickPick {
        disk: erasable(d),
        title: card.title.clone(),
        reopen,
        delete_os: p.delete_os.into_iter().collect(),
        destroy: p.destroy.into_iter().collect(),
        internal: d.internal == Some(true),
        encrypted: reopen && d.old_encrypted,
        second: None,
        all_space: false,
        other_old,
        rest: Vec::new(),
        without_lost: false,
        token: String::new(),
    })
}

/// The `install/plan` body that checks a stick card's pick before it is
/// kept: keep running, the disk to prepare (with its confirmed Windows or
/// macOS delete) or the old archive to open again.
pub fn stick_plan_body(p: &StickPick) -> Value {
    let disk = &p.disk.disk;
    let mut v = serde_json::json!({"system": null, "keep_running": true});
    if p.reopen {
        v["data"] = serde_json::json!([]);
        v["reopen"] = serde_json::json!(p.old_names());
    } else {
        v["data"] = serde_json::json!([disk]);
        if let Some((two, _)) = &p.second {
            v["data"] = serde_json::json!([disk, two.disk]);
            if p.all_space {
                v["space"] = serde_json::json!("all");
            }
        }
        // Live greys internal disks and scenario C outside ones, so the
        // card's disk tells the way; the installer checks it again.
        v["internal"] = serde_json::json!(p.internal);
        if !p.delete_os.is_empty() {
            v["delete_os"] = serde_json::json!(p.delete_os);
        }
        if !p.destroy.is_empty() {
            v["destroy_archive"] = serde_json::json!(p.destroy);
        }
    }
    v
}

/// The pick as that plan sees it, or `None` when the plan would do
/// something else (another disk, a disk swapped under the same name, an
/// erase for a restore). A disk with Windows or macOS has no contents in
/// the disk list (it is not usable there); the plan, made with the
/// confirmed delete, names them, so the pick takes the plan's contents and
/// the plan after the password must find them again unchanged.
pub fn stick_plan_check(p: &StickPick, plan: &crate::model::install::Plan) -> Option<StickPick> {
    if p.reopen {
        return crate::model::install::reopen_starts_unasked(plan, &p.old_names())
            .then(|| p.clone());
    }
    // The archive that was confirmed, not another disk in its place.
    let planned = |disk: &str| {
        plan.erases
            .iter()
            .find(|(n, ..)| n == disk)
            .map(|(.., c)| c)
    };
    if !p
        .destroy
        .iter()
        .all(|d| planned(d).is_some_and(|c| crate::model::install::is_old_archive(c)))
    {
        return None;
    }
    let confirmed = |d: &String| p.delete_os.contains(d) || p.destroy.contains(d);
    if p.second.is_some() {
        // Both exactly as the cards showed them. What a confirmed delete
        // takes is named only by the plan.
        let mut out = p.clone();
        out.token.clone_from(&plan.confirm_token);
        let second = out.second.iter_mut().map(|(d, _)| d);
        for d in std::iter::once(&mut out.disk).chain(second) {
            if confirmed(&d.disk)
                && let Some(c) = planned(&d.disk)
            {
                d.contents = c.clone();
            }
        }
        return crate::model::install::plan_erases(plan, &out.disks(), p.all_space).then_some(out);
    }
    let d = &p.disk;
    let [(name, _, _, contents)] = plan.erases.as_slice() else {
        return None;
    };
    let [(id_name, model, bytes)] = plan.erase_ids.as_slice() else {
        return None;
    };
    let same = *name == d.disk
        && *id_name == d.disk
        && *model == d.model
        && *bytes == d.size_bytes
        && d.size_bytes > 0
        && plan.reopen.is_empty();
    // Without a confirmed delete the disk list's contents must already be
    // the plan's (nothing new appeared on the disk since).
    if !same || (!confirmed(&d.disk) && *contents != d.contents) {
        return None;
    }
    let mut out = p.clone();
    out.token.clone_from(&plan.confirm_token);
    out.disk.contents = contents.clone();
    Some(out)
}

/// A sample (alp-installer's home fixture: Windows SSD inside, empty and
/// full hard disks, the start stick, an old archive), for the tests.
pub fn sample() -> Vec<Disk> {
    let wiz = serde_json::json!(["popup", "stop", "last_chance"]);
    let live = serde_json::json!(["live_stick_only", "popup", "stop", "last_chance"]);
    crate::model::install::disks(&serde_json::json!({"disks": [
        {"name": "nvme0n1", "model": "Internal disk", "kind": "ssd", "size": "512 GB",
         "usable": false, "contents": [], "offers": {
            "full_system": {"show": "pick", "group": "disks", "caution": "windows",
                "actions": [{"do": "delete", "loss": "windows", "confirm": wiz}]},
            "full_archive": {"show": "pick", "group": "disks", "caution": "windows",
                "actions": [{"do": "delete", "loss": "windows", "confirm": wiz}]},
            "live_archive": {"show": "pick", "group": "disks", "caution": "windows",
                "actions": [{"do": "delete", "loss": "windows", "confirm": live}]},
            "portable": {"show": "pick", "group": "disks", "caution": "windows",
                "actions": [{"do": "folder"}]},
            "restore": {"show": "hidden"}}},
        {"name": "sda", "model": "Toshiba Canvio", "kind": "hdd", "size": "1 TB",
         "usable": true, "roles": ["system", "data"], "contents": [], "offers": {
            "full_system": {"show": "pick", "group": "disks", "actions": [{"do": "use"}]},
            "full_archive": {"show": "pick", "group": "disks", "actions": [{"do": "use"}]},
            "restore": {"show": "hidden"}}},
        {"name": "sdb", "model": "WD Elements", "kind": "hdd", "size": "4 TB",
         "usable": true, "roles": ["data"], "contents": ["ntfs \"Photos\" (4000 GB)"], "offers": {
            "full_archive": {"show": "pick", "group": "disks",
                "actions": [{"do": "delete", "loss": "files", "confirm": wiz}]},
            "portable": {"show": "pick", "group": "disks", "actions": [{"do": "folder"}]}}},
        {"name": "sdc", "model": "SanDisk", "kind": "usb", "size": "32 GB",
         "usable": false, "contents": [], "offers": {
            "full_system": {"show": "locked", "why": "start_stick"},
            "full_archive": {"show": "locked", "why": "start_stick"}}},
        {"name": "sdd", "model": "Seagate Backup", "kind": "hdd", "size": "2 TB",
         "usable": false, "reopenable": true, "contents": [], "offers": {
            "full_archive": {"show": "pick", "group": "old_archives",
                "actions": [{"do": "restore"}, {"do": "destroy", "confirm": wiz}]},
            "restore": {"show": "pick", "group": "old_archives",
                "actions": [{"do": "restore"}]}}}
    ]}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::install;
    use serde_json::json;

    fn home() -> Vec<Disk> {
        sample()
    }

    fn labels(c: &Card) -> Vec<&str> {
        c.buttons.iter().map(|b| b.label.as_str()).collect()
    }

    /// Owner 2026-12-30: an old ALP-OS is deleted like Windows, by name.
    #[test]
    fn an_old_alp_os_is_named_and_sent() {
        let del = json!({"do": "delete", "loss": "alp_os",
            "confirm": ["popup", "stop", "last_chance"]});
        let pick = json!({"show": "pick", "group": "disks", "actions": [del]});
        let list = install::disks(&json!({"disks": [
            {"name": "sda", "model": "Old PC disk", "kind": "ssd", "size": "500 GB",
             "usable": false, "contents": [],
             "offers": {"full_system": pick, "full_archive": pick, "live_archive": pick}}]}));
        for page in [Page::FullSystem, Page::FullArchive, Page::LiveArchive] {
            let c = cards(&list, page);
            assert_eq!(c.disks[0].chips, [Chip::HasAlpOs]);
            assert!(labels(&c.disks[0])[0].starts_with("Delete the old ALP-OS and "));
            let p = picked(page, "sda", &c.disks[0].buttons[0].action).unwrap();
            assert_eq!(p.delete_os.as_deref(), Some("sda"));
        }
    }

    #[test]
    fn archive_page_like_the_demo() {
        let c = cards(&home(), Page::FullArchive);
        // Old archive on top: restore, or destroy through the wizard.
        assert_eq!(c.old_archives.len(), 1);
        assert_eq!(
            labels(&c.old_archives[0]),
            ["Restore ALP-Archive", "Destroy ALP-Archive"]
        );
        assert_eq!(c.old_archives[0].chips, [Chip::OldArchive]);
        assert!(c.old_archives[0].buttons[1].deletes());
        // The empty hard disk is recommended and first.
        assert_eq!(c.disks[0].disk, "sda");
        assert_eq!(c.disks[0].chips, [Chip::Recommended, Chip::Empty]);
        assert_eq!(labels(&c.disks[0]), ["Use for ALP-Archive"]);
        // Files: red, through the wizard.
        let of = |n: &str| c.disks.iter().find(|c| c.disk == n).unwrap();
        assert_eq!(of("sdb").chips, [Chip::FilesFound]);
        assert_eq!(labels(of("sdb")), ["Delete files and use"]);
        assert!(of("sdb").buttons[0].deletes());
        // Windows too (owner 2026-12-30).
        assert_eq!(of("nvme0n1").chips, [Chip::HasWindows]);
        assert_eq!(labels(of("nvme0n1")), ["Delete Windows and use"]);
        assert!(of("nvme0n1").buttons[0].deletes());
        // The stick is greyed with its reason.
        let locked: Vec<_> = c
            .locked
            .iter()
            .map(|c| (c.disk.as_str(), c.locked.as_deref()))
            .collect();
        assert_eq!(locked, [("sdc", Some("start_stick"))]);
    }

    #[test]
    fn an_ssd_on_usb_says_so_and_changes_no_advice() {
        let scan = |ssd: bool| {
            crate::model::install::disks(&json!({"disks": [
                {"name": "sdb", "model": "Adapter", "kind": "usb", "transport": "usb", "ssd": ssd,
                 "internal": false, "usable": true, "roles": ["system"], "offers": {"full_system":
                 {"show": "pick", "group": "disks", "actions": [{"do": "use"}]}}}]}))
        };
        let (yes, no) = (
            cards(&scan(true), Page::FullSystem),
            cards(&scan(false), Page::FullSystem),
        );
        let (a, b) = (&yes.disks[0], &no.disks[0]);
        assert_eq!(
            (a.kind_shown.as_str(), b.kind_shown.as_str()),
            ("SSD", "USB")
        );
        assert_eq!(
            (&a.kind, &a.buttons, &a.chips),
            (&b.kind, &b.buttons, &b.chips)
        );
    }

    #[test]
    fn system_page_and_the_windows_disk() {
        let c = cards(&home(), Page::FullSystem);
        // No empty SSD: the empty hard disk is recommended.
        assert_eq!(c.disks[0].disk, "sda");
        assert_eq!(labels(&c.disks[0]), ["Use for ALP-OS"]);
        let w = c.disks.iter().find(|c| c.disk == "nvme0n1").unwrap();
        assert_eq!(w.chips, [Chip::HasWindows]);
        assert_eq!(labels(w), ["Delete Windows and install ALP-OS"]);
        // The button hands the wizard exactly what alpd asked for.
        let wiz = crate::delete_wizard::Wizard::from_offer(&w.buttons[0].action, &w.title).unwrap();
        assert_eq!(wiz.popup().0, "WINDOWS found on this hard disk");
        // The same disk with encrypted Linux on it instead.
        let mut found = home();
        let d = found.iter_mut().find(|d| d.name == "nvme0n1").unwrap();
        d.reason = None;
        let page = &mut d.offers["full_system"];
        page["caution"] = Value::Null;
        page["actions"][0]["loss"] = "encrypted".into();
        let c = cards(&found, Page::FullSystem);
        let e = c.disks.iter().find(|c| c.disk == "nvme0n1").unwrap();
        assert_eq!(e.chips, [Chip::Encrypted]);
        assert_eq!(labels(e), ["Delete everything and install ALP-OS"]);
    }

    #[test]
    fn portable_never_deletes_and_restore_lists_only_old_archives() {
        let p = cards(&home(), Page::Portable);
        assert!(
            p.disks
                .iter()
                .chain(&p.old_archives)
                .flat_map(|c| &c.buttons)
                .all(|b| !b.deletes())
        );
        assert!(
            p.disks
                .iter()
                .any(|c| c.disk == "nvme0n1" && c.chips == [Chip::HasWindows])
        );
        let r = cards(&home(), Page::Restore);
        assert!(r.disks.is_empty());
        assert_eq!(r.old_archives[0].disk, "sdd");
        assert_eq!(labels(&r.old_archives[0]), ["Restore ALP-Archive"]);
    }

    #[test]
    fn live_internal_delete_starts_with_the_stick_screen() {
        let c = cards(&home(), Page::LiveArchive);
        let w = c.disks.iter().find(|c| c.disk == "nvme0n1").unwrap();
        assert_eq!(labels(w), ["Delete Windows and use"]);
        assert_eq!(w.buttons[0].action["confirm"][0], "live_stick_only");
    }

    #[test]
    fn an_older_alpd_without_offers_shows_nothing_to_pick() {
        let d = install::disks(&json!({"disks": [{"name": "sda", "usable": true}]}));
        assert_eq!(cards(&d, Page::FullSystem), Cards::default());
    }

    #[test]
    fn the_first_disk_is_kept_over_a_refresh_only_while_it_is_the_same() {
        let before = home();
        let first = "sda".to_string();
        let mut now = before.clone();
        now.push(Disk {
            name: "sde".into(),
            ..before[1].clone()
        });
        let kept = still_there(&before, &now, Some(&first));
        assert_eq!(kept.as_deref(), Some("sda"));
        assert_eq!(still_there(&before, &now, None), None);
        // Unplugged, or another disk under its name.
        now.retain(|d| d.name != "sda");
        assert_eq!(still_there(&before, &now, Some(&first)), None);
        now.push(Disk {
            size_bytes: 7,
            ..before[1].clone()
        });
        assert_eq!(still_there(&before, &now, Some(&first)), None);
    }

    #[test]
    fn picks_the_installer_would_refuse_are_greyed() {
        let mut d = home();
        // An empty USB disk the disk rules offer for ALP-OS, but too small
        // or not a system disk for the installer; a locked (encrypted)
        // disk inside offered for deleting.
        let mut usb = d[1].clone();
        usb.name = "sde".into();
        usb.can_be_system = false;
        let mut enc = d[2].clone();
        enc.name = "sdf".into();
        enc.usable = false;
        enc.can_be_data = false;
        enc.reason = Some(("encrypted".into(), "Locked.".into()));
        d.push(usb);
        d.push(enc);
        // The first in the list, and still never the one recommended.
        let mut first = d.clone();
        first.rotate_right(2);
        let sys = cards_for(&first, Page::FullSystem, None);
        assert!(sys.disks.iter().all(|c| c.disk != "sde"));
        assert!(sys.disks[0].chips.contains(&Chip::Recommended));
        let sys = cards_for(&d, Page::FullSystem, None);
        assert!(sys.disks.iter().all(|c| c.disk != "sde"));
        assert!(sys.locked.iter().any(|c| c.disk == "sde"));
        // The Windows disk stays: deleting Windows makes it usable.
        assert!(sys.disks.iter().any(|c| c.disk == "nvme0n1"));
        let arch = cards_for(&d, Page::FullArchive, None);
        let f = arch.locked.iter().find(|c| c.disk == "sdf").unwrap();
        assert_eq!(f.locked.as_deref(), Some("encrypted"));
    }

    #[test]
    fn real_setup_greys_the_system_disk_and_offers_restore_and_destroy() {
        let c = cards_for(&home(), Page::FullArchive, Some("sda"));
        let sda = c.locked.iter().find(|c| c.disk == "sda").unwrap();
        assert_eq!(sda.locked.as_deref(), Some("chosen_for_system"));
        assert!(c.disks.iter().all(|c| c.disk != "sda"));
        assert_eq!(
            labels(&c.old_archives[0]),
            ["Restore ALP-Archive", "Destroy ALP-Archive"]
        );
        // Step 1 itself is unchanged.
        assert_eq!(
            cards_for(&home(), Page::FullSystem, Some("sda")),
            cards(&home(), Page::FullSystem)
        );
    }

    /// Every way to erase the disk runs from one of these cards.
    #[test]
    fn a_disk_of_an_archive_of_several_says_so_on_every_page() {
        let mut d = home();
        for disk in &mut d {
            disk.archive_line = Some(format!("with {}", disk.name));
        }
        for page in [
            Page::FullSystem,
            Page::FullArchive,
            Page::LiveArchive,
            Page::SecondDisk,
        ] {
            let c = cards_for(&d, page, None);
            let all: Vec<&Card> = c.old_archives.iter().chain(&c.disks).collect();
            assert!(!all.is_empty(), "{page:?}");
            for c in all {
                assert_eq!(c.archive_line, Some(format!("with {}", c.disk)), "{page:?}");
            }
        }
    }

    #[test]
    fn half_an_old_archive_is_not_restored_over_its_other_half() {
        let mut d = home();
        d[4].same_archive = vec!["sda".into()];
        let c = cards_for(&d, Page::FullArchive, Some("sda"));
        assert!(c.old_archives.is_empty());
        let sdd = c.disks.iter().find(|c| c.disk == "sdd").unwrap();
        assert!(sdd.half);
        assert_eq!(labels(sdd), ["Destroy ALP-Archive"]);
        // ALP-OS on another disk: restored as ever.
        let c = cards_for(&d, Page::FullArchive, Some("sdb"));
        assert_eq!(c.old_archives[0].buttons.len(), 2);
        assert!(!c.old_archives[0].half);
        // Not even a button left: greyed, with why.
        let o = &mut d[4].offers["full_archive"]["actions"];
        o.as_array_mut().unwrap().retain(|a| a["do"] == "restore");
        let c = cards_for(&d, Page::FullArchive, Some("sda"));
        assert!(
            c.locked
                .iter()
                .any(|c| c.disk == "sdd" && c.locked.is_some())
        );
    }

    /// An old archive on a disk inside the computer, as alp-installer offers
    /// it for ALP-OS.
    #[test]
    fn an_old_archive_can_make_room_for_alp_os() {
        let mut d = home();
        d[4].offers["full_system"] = json!({"show": "pick", "group": "old_archives",
            "actions": [{"do": "destroy", "confirm": ["popup", "stop", "last_chance"]}]});
        let c = cards_for(&d, Page::FullSystem, None);
        let old = &c.old_archives[0];
        assert_eq!(labels(old), ["Destroy ALP-Archive and install ALP-OS"]);
        assert!(old.buttons[0].deletes());
        let action = &old.buttons[0].action;
        assert!(crate::delete_wizard::Wizard::from_offer(action, &old.title).is_some());
        let p = picked(Page::FullSystem, "sdd", action).unwrap();
        assert_eq!(
            (p.system.as_deref(), p.destroy.as_deref()),
            (Some("sdd"), Some("sdd"))
        );
        assert_eq!((p.data, p.delete_os), (None, None));
    }

    #[test]
    fn second_disk_other_internal_disks_the_empty_ones_first() {
        let mut d = home();
        // Another empty hard disk, and an empty USB stick (never offered).
        let mut extra = d[1].clone();
        extra.name = "sde".into();
        let mut usb = d[1].clone();
        usb.name = "sdf".into();
        usb.kind = "usb".into();
        // On USB and not known as a hard disk or SSD: not offered either.
        let mut unknown = d[1].clone();
        unknown.name = "sdg".into();
        unknown.usb = true;
        d.push(unknown);
        // A USB hard disk or SSD is.
        let mut outside = usb.clone();
        outside.name = "sdh".into();
        outside.usb = true;
        outside.usb_drive = true;
        d.push(extra);
        d.push(usb);
        d.push(outside);
        let names = |v: Vec<Card>| v.into_iter().map(|c| c.disk).collect::<Vec<_>>();
        let full = ["sdh", "nvme0n1", "sdb", "sdd"];
        let and = |first: &'static str| [&[first][..], &full].concat();
        assert_eq!(names(second_disks(&d, "sda", None)), and("sde"));
        assert_eq!(names(second_disks(&d, "sde", None)), and("sda"));
        // Beside a stick as the first disk there is no second one.
        assert!(second_disks(&d, "sdf", None).is_empty());
        // Never the disk for ALP-OS.
        assert_eq!(names(second_disks(&d, "sde", Some("sda"))), full);
        assert_eq!(
            names(second_disks(&d, "sde", Some("nvme0n1"))),
            ["sda", "sdh", "sdb", "sdd"]
        );
        let all = second_disks(&d, "sda", None);
        assert!(all[0].chips == [Chip::Empty] && !all[0].buttons[0].deletes());
        // One that is not empty has only the button that deletes, and that
        // one opens the wizard: an old archive is not restored here.
        for c in &all[2..] {
            assert_eq!(c.buttons.len(), 1, "{}", c.disk);
            assert!(c.buttons[0].deletes(), "{}", c.disk);
            let action = &c.buttons[0].action;
            assert!(crate::delete_wizard::Wizard::from_offer(action, &c.title).is_some());
        }
    }

    #[test]
    fn picks_name_only_the_confirmed_os_disk() {
        let wiz = json!(["popup", "stop", "last_chance"]);
        let win = json!({"do": "delete", "loss": "windows", "confirm": wiz});
        let p = picked(Page::FullSystem, "nvme0n1", &win).unwrap();
        assert_eq!(p.system.as_deref(), Some("nvme0n1"));
        assert_eq!(p.delete_os.as_deref(), Some("nvme0n1"));
        // Deleting files is no OS delete.
        let files = json!({"do": "delete", "loss": "files", "confirm": wiz});
        let p = picked(Page::FullArchive, "sdb", &files).unwrap();
        assert_eq!((p.data.as_deref(), p.delete_os), (Some("sdb"), None));
        let p = picked(Page::FullArchive, "sdb", &win).unwrap();
        assert_eq!(p.data.as_deref(), Some("sdb"));
        assert_eq!(p.delete_os.as_deref(), Some("sdb"));
        let p = picked(Page::LiveArchive, "nvme0n1", &win).unwrap();
        assert_eq!(p.delete_os.as_deref(), Some("nvme0n1"));
        let p = picked(Page::FullArchive, "sdd", &json!({"do": "restore"})).unwrap();
        assert_eq!((p.reopen.as_deref(), p.data), (Some("sdd"), None));
        // Destroying: the new archive is made on that very disk.
        let p = picked(Page::FullArchive, "sdd", &json!({"do": "destroy"})).unwrap();
        assert_eq!((p.data.as_deref(), p.reopen), (Some("sdd"), None));
        assert_eq!(p.destroy.as_deref(), Some("sdd"));
        for page in [Page::Restore, Page::Portable] {
            assert!(picked(page, "sdd", &json!({"do": "destroy"})).is_none());
        }
        assert!(picked(Page::Portable, "sdb", &json!({"do": "folder"})).is_none());
        assert!(picked(Page::FullSystem, "sdd", &json!({"do": "restore"})).is_none());
    }

    /// The home sample seen from the stick: the two hard disks plugged in
    /// (USB) and offered for an archive; the old archive unencrypted or not.
    fn stick_home(old_encrypted: bool) -> Vec<Disk> {
        let mut d = home();
        for x in d.iter_mut() {
            x.internal = Some(x.name == "nvme0n1");
            x.usb = x.name != "nvme0n1";
            x.usb_drive = x.usb;
            x.size_bytes = 512_000_000_000;
        }
        d[1].offers["live_archive"] = json!({"show": "pick", "group": "disks",
            "actions": [{"do": "use"}]});
        d[2].offers["live_archive"] = json!({"show": "pick", "group": "disks",
            "actions": [{"do": "delete", "loss": "files",
                "confirm": ["popup", "stop", "last_chance"]}]});
        d[2].can_be_data = true;
        d[4].offers["live_archive"] = json!({"show": "pick", "group": "old_archives",
            "actions": [{"do": "restore"}, {"do": "destroy",
                "confirm": ["popup", "stop", "last_chance"]}]});
        d[4].old_encrypted = old_encrypted;
        d
    }

    fn locked_why(c: &Cards, disk: &str) -> Option<String> {
        c.locked.iter().find(|c| c.disk == disk)?.locked.clone()
    }

    #[test]
    fn live_archive_greys_the_disk_inside() {
        let c = stick_cards(&stick_home(false), StickWay::Live);
        assert_eq!(locked_why(&c, "nvme0n1").as_deref(), Some(LIVE_INTERNAL));
        let usable: Vec<_> = c.disks.iter().map(|c| c.disk.as_str()).collect();
        assert_eq!(usable, ["sda", "sdb"]);
        assert_eq!(c.disks[0].chips, [Chip::Recommended, Chip::Empty]);
        assert_eq!(labels(&c.disks[1]), ["Delete files and use"]);
        assert_eq!(c.old_archives[0].disk, "sdd");
    }

    #[test]
    fn inside_this_computer_offers_only_the_disk_inside() {
        let d = stick_home(false);
        let c = stick_cards(&d, StickWay::Internal);
        assert_eq!(locked_why(&c, "sda").as_deref(), Some(C_EXTERNAL));
        assert_eq!(locked_why(&c, "sdb").as_deref(), Some(C_EXTERNAL));
        let w = c.disks.iter().find(|c| c.disk == "nvme0n1").unwrap();
        assert_eq!(labels(w), ["Delete Windows and use"]);
        // The wizard starts with "starts only with the USB stick".
        assert_eq!(w.buttons[0].action["confirm"][0], "live_stick_only");
        let p = stick_pick(&d, StickWay::Internal, "nvme0n1", &w.buttons[0].action).unwrap();
        assert!(p.internal && !p.reopen);
        assert_eq!(
            (&p.delete_os[..], p.destroy.len()),
            (&["nvme0n1".to_string()][..], 0)
        );
        assert_eq!(p.disk.disk, "nvme0n1");
    }

    #[test]
    fn a_stick_pick_needs_the_button_on_the_card() {
        let d = stick_home(false);
        let use_it = json!({"do": "use"});
        let p = stick_pick(&d, StickWay::Live, "sda", &use_it).unwrap();
        assert!(p.delete_os.is_empty() && !p.reopen && !p.internal);
        assert_eq!(p.title, "Toshiba Canvio");
        // Not on Live: the disk inside, even with the right words.
        let win = json!({"do": "delete", "loss": "windows",
            "confirm": ["live_stick_only", "popup", "stop", "last_chance"]});
        assert!(stick_pick(&d, StickWay::Live, "nvme0n1", &win).is_none());
        // A delete the card does not offer (sda is empty).
        let del = json!({"do": "delete", "loss": "files",
            "confirm": ["popup", "stop", "last_chance"]});
        assert!(stick_pick(&d, StickWay::Live, "sda", &del).is_none());
        // Unknown disk.
        assert!(stick_pick(&d, StickWay::Live, "sdz", &use_it).is_none());
    }

    #[test]
    fn the_stick_restores_an_old_archive_encrypted_or_not() {
        let restore = json!({"do": "restore"});
        let plain = stick_home(false);
        let c = stick_cards(&plain, StickWay::Restore);
        assert_eq!(labels(&c.old_archives[0]), ["Restore ALP-Archive"]);
        let p = stick_pick(&plain, StickWay::Restore, "sdd", &restore).unwrap();
        assert!(p.reopen && p.delete_os.is_empty() && !p.encrypted);
        // ADR 0041 (0.3): an encrypted one too, marked so the stick's index
        // is encrypted and the restore page asks for the password or words.
        let enc = stick_home(true);
        let c = stick_cards(&enc, StickWay::Restore);
        assert_eq!(c.old_archives[0].disk, "sdd");
        assert_eq!(locked_why(&c, "sdd"), None);
        let p = stick_pick(&enc, StickWay::Restore, "sdd", &restore).unwrap();
        assert!(p.reopen && p.encrypted);
        // Erasing a disk is never marked encrypted.
        let p = stick_pick(&enc, StickWay::Live, "sda", &json!({"do": "use"})).unwrap();
        assert!(!p.encrypted);
        // An alpd that does not say counts as encrypted.
        let old = install::disks(&json!({"disks": [{"name": "sdd", "usable": false,
            "reopenable": true}]}));
        assert!(old[0].old_encrypted);
    }

    #[test]
    fn inside_this_computer_keeps_off_a_second_disk_next_to_windows() {
        // An empty second disk inside, next to the Windows disk.
        let mut d = stick_home(false);
        let mut second = d[1].clone();
        second.name = "sde".into();
        second.usb = false;
        second.internal = Some(true);
        d.push(second);
        let c = stick_cards(&d, StickWay::Internal);
        assert_eq!(locked_why(&c, "sde").as_deref(), Some(OWN_DISKS_RISK));
        // The Windows disk itself may still be deleted and used.
        assert!(c.disks.iter().any(|c| c.disk == "nvme0n1"));
        // Without Windows inside, the empty disk is offered.
        let clean: Vec<Disk> = d.into_iter().filter(|x| x.name != "nvme0n1").collect();
        let c = stick_cards(&clean, StickWay::Internal);
        assert!(c.disks.iter().any(|c| c.disk == "sde"));
    }

    #[test]
    fn a_disk_alpd_cannot_place_is_kept_off_both_ways() {
        let mut d = stick_home(false);
        for x in d.iter_mut() {
            x.internal = None;
        }
        assert_eq!(
            locked_why(&stick_cards(&d, StickWay::Live), "sda").as_deref(),
            Some(LIVE_INTERNAL)
        );
        assert_eq!(
            locked_why(&stick_cards(&d, StickWay::Internal), "nvme0n1").as_deref(),
            Some(C_EXTERNAL)
        );
    }

    #[test]
    fn an_old_archive_on_two_disks_is_opened_with_both() {
        use crate::model::install;
        for enc in [false, true] {
            let mut d = stick_home(enc);
            for (name, encrypted) in [("sdf", enc), ("sdg", enc), ("sdh", !enc)] {
                let mut other = d[4].clone();
                other.name = name.into();
                other.old_encrypted = encrypted;
                d.push(other);
            }
            let names = |l: &[&str]| l.iter().map(|n| n.to_string()).collect::<Vec<_>>();
            for one in ["sdd", "sdf"] {
                let p = stick_pick(&d, StickWay::Restore, one, &json!({"do": "restore"})).unwrap();
                assert_eq!(p.old_names(), names(&[one]));
                // Its kind only: an encrypted archive has no plain disk.
                assert_eq!(p.other_old.len(), 2);
                let both = p.clone().with_old(&names(&["sdd", "sdf"])).unwrap();
                assert_eq!(
                    both.titles().matches(", ").count(),
                    1 + 2 * p.title.matches(", ").count()
                );
                let body = stick_plan_body(&both);
                assert_eq!(body["reopen"].as_array().unwrap().len(), 2);
                assert_eq!(both.disk_names(), both.old_names());
                assert_eq!(body["data"], json!([]));
                let plan = |l: &[&str]| {
                    install::plan(&json!({"erases": [], "reopen": l, "confirm_token": "ab"}))
                };
                assert!(stick_plan_check(&both, &plan(&["sdf", "sdd"])).is_some());
                for other in [
                    &["sdd"][..],
                    &["sdd", "sdg"],
                    &["sdd", "sdf", "sdg"],
                    &["sdd", "sdd"],
                ] {
                    assert!(stick_plan_check(&both, &plan(other)).is_none());
                }
                // Not the picked disk, or one that no card shows.
                assert!(p.clone().with_old(&names(&["sdg"])).is_none());
                assert!(p.clone().with_old(&names(&["sdd", "sdf", "sdh"])).is_none());
            }
        }
    }

    #[test]
    fn a_saved_password_greys_the_cards_of_the_other_kind() {
        let restore = json!({"do": "restore"});
        for enc in [false, true] {
            let d = stick_home(enc);
            // The same kind stays as it was.
            let same = same_kind(&d, StickWay::Restore, Some(true), Some(enc));
            assert!(stick_pick(&same, StickWay::Restore, "sdd", &restore).is_some());
            let other = same_kind(&d, StickWay::Restore, Some(true), Some(!enc));
            let c = stick_cards(&other, StickWay::Restore);
            assert!(c.old_archives.is_empty());
            assert_eq!(locked_why(&c, "sdd").as_deref(), Some(OTHER_KIND));
            assert!(stick_pick(&other, StickWay::Restore, "sdd", &restore).is_none());
            // A new archive was picked: the old one is not restored now.
            let new = same_kind(&d, StickWay::Live, Some(false), Some(enc));
            assert!(stick_pick(&new, StickWay::Live, "sdd", &restore).is_none());
            // Nothing settled yet: nothing changes.
            assert_eq!(same_kind(&d, StickWay::Restore, None, None), d);
        }
    }

    #[test]
    fn two_disks_while_running_from_the_stick() {
        let mut d = stick_home(false);
        let mut other = d.iter().find(|d| d.name == "sda").unwrap().clone();
        other.name = "sde".into();
        other.model = "WD Red".into();
        d.push(other);
        assert!(stick_has_two(&d));
        let names = |v: Vec<Card>| v.into_iter().map(|c| c.disk).collect::<Vec<_>>();
        // The empty one first; never one inside, or beside a restore.
        assert_eq!(
            names(stick_second_disks(&d, StickWay::Live, "sda")),
            ["sde", "sdb", "sdd"]
        );
        assert!(stick_second_disks(&d, StickWay::Restore, "sda").is_empty());
        // Not beside a stick, and not a stick.
        let mut stick = d.clone();
        stick
            .iter_mut()
            .find(|d| d.name == "sda")
            .unwrap()
            .usb_drive = false;
        assert!(stick_second_disks(&stick, StickWay::Live, "sda").is_empty());
        assert_eq!(
            names(stick_second_disks(&stick, StickWay::Live, "sde")),
            ["sdb", "sdd"]
        );
        let use_it = json!({"do": "use"});
        let one = stick_pick(&d, StickWay::Live, "sda", &json!({"do": "use"})).unwrap();
        // Also not one with files without the button that deletes them.
        for no in ["sda", "sdb", "sdd", "nvme0n1", "sdz"] {
            assert!(
                one.clone()
                    .with_second(&d, StickWay::Live, no, &use_it, false)
                    .is_none()
            );
        }
        let two = one
            .clone()
            .with_second(&d, StickWay::Live, "sde", &use_it, false)
            .unwrap();
        assert_eq!(stick_plan_body(&two)["data"], json!(["sda", "sde"]));
        assert!(stick_plan_body(&two).get("space").is_none());
        assert_eq!(
            two.titles(),
            format!("{}, {}", two.title, two.second.as_ref().unwrap().1)
        );
        let plan = |profile: &str, names: &[&str]| {
            install::plan(&json!({
                "erases": names.iter().map(|n| {
                    let x = d.iter().find(|x| x.name == *n).unwrap();
                    json!({"name": n, "model": x.model, "size": x.size,
                           "size_bytes": x.size_bytes, "contents": []})
                }).collect::<Vec<_>>(),
                "pool": {"data_profile": profile},
                "confirm_token": "t",
            }))
        };
        assert!(stick_plan_check(&two, &plan("raid1", &["sda", "sde"])).is_some());
        // Another disk, only one of them, or not the copy that was chosen.
        assert!(stick_plan_check(&two, &plan("raid1", &["sda", "sdb"])).is_none());
        assert!(stick_plan_check(&two, &plan("raid1", &["sda"])).is_none());
        assert!(stick_plan_check(&two, &plan("single", &["sda", "sde"])).is_none());
        let all = one
            .with_second(&d, StickWay::Live, "sde", &use_it, true)
            .unwrap();
        assert_eq!(stick_plan_body(&all)["space"], "all");
        assert!(stick_plan_check(&all, &plan("single", &["sda", "sde"])).is_some());
        assert!(stick_plan_check(&all, &plan("raid1", &["sda", "sde"])).is_none());
    }

    /// The owner's laptop: an old archive on the hard disk inside, Windows on
    /// the SSD inside (owner 2026-12-30).
    fn laptop() -> Vec<Disk> {
        let mut d = stick_home(false);
        d.retain(|x| x.name == "nvme0n1" || x.name == "sdd");
        for x in &mut d {
            x.internal = Some(true);
            x.usb = false;
        }
        d
    }

    #[test]
    fn an_old_archive_inside_can_be_destroyed_from_the_stick() {
        let mut d = laptop();
        let destroy = json!({"do": "destroy", "confirm": ["popup", "stop", "last_chance"]});
        for way in [StickWay::Live, StickWay::Internal] {
            let c = stick_cards(&d, way);
            assert_eq!(
                labels(&c.old_archives[0]),
                ["Restore ALP-Archive", "Destroy ALP-Archive"],
                "{way:?}"
            );
            let p = stick_pick(&d, way, "sdd", &destroy).unwrap();
            assert_eq!(p.destroy, ["sdd"]);
            assert_eq!(stick_plan_body(&p)["internal"], true);
        }
        // Windows inside stays greyed for ALP-OS Live.
        let c = stick_cards(&d, StickWay::Live);
        assert_eq!(locked_why(&c, "nvme0n1").as_deref(), Some(LIVE_INTERNAL));
        // A disk alpd cannot place is only opened again.
        d[1].internal = None;
        for way in [StickWay::Live, StickWay::Internal] {
            let c = stick_cards(&d, way);
            assert_eq!(labels(&c.old_archives[0]), ["Restore ALP-Archive"]);
        }
    }

    #[test]
    fn a_second_disk_that_is_not_empty_is_erased_only_as_confirmed() {
        let d = laptop();
        assert!(stick_has_two(&d));
        let win = json!({"do": "delete", "loss": "windows",
            "confirm": ["live_stick_only", "popup", "stop", "last_chance"]});
        let destroy = json!({"do": "destroy", "confirm": ["popup", "stop", "last_chance"]});
        let one = stick_pick(&d, StickWay::Internal, "nvme0n1", &win).unwrap();
        let two = one
            .with_second(&d, StickWay::Internal, "sdd", &destroy, false)
            .unwrap();
        assert!(two.deletes());
        let body = stick_plan_body(&two);
        assert_eq!(body["data"], json!(["nvme0n1", "sdd"]));
        assert_eq!(body["delete_os"], json!(["nvme0n1"]));
        assert_eq!(body["destroy_archive"], json!(["sdd"]));
        let plan = |second: &str| {
            let of = |n: &str, what: &str| {
                let x = d.iter().find(|x| x.name == n).unwrap();
                json!({"name": n, "model": x.model, "size": x.size,
                       "size_bytes": x.size_bytes, "contents": [what]})
            };
            install::plan(&json!({
                "erases": [of("nvme0n1", "an operating system (Windows)"), of("sdd", second)],
                "pool": {"data_profile": "raid1"}, "confirm_token": "t",
            }))
        };
        let ok = stick_plan_check(&two, &plan("an old ALP-Archive")).unwrap();
        assert_eq!(ok.disks()[1].contents, ["an old ALP-Archive"]);
        // Another disk took its name since the wizard.
        assert!(stick_plan_check(&two, &plan("exfat \"Photos\" (1 TB)")).is_none());
        // Files on the second disk must be the ones its card showed.
        let d = stick_home(false);
        let files = &stick_second_disks(&d, StickWay::Live, "sda")[0];
        assert_eq!(files.disk, "sdb");
        let two = stick_pick(&d, StickWay::Live, "sda", &json!({"do": "use"}))
            .unwrap()
            .with_second(&d, StickWay::Live, "sdb", &files.buttons[0].action, false)
            .unwrap();
        assert!(two.deletes() && two.destroy.is_empty() && two.delete_os.is_empty());
        let plan = |contents: Value| {
            let of = |n: &str, what: Value| {
                let x = d.iter().find(|x| x.name == n).unwrap();
                json!({"name": n, "model": x.model, "size": x.size,
                       "size_bytes": x.size_bytes, "contents": what})
            };
            install::plan(&json!({
                "erases": [of("sda", json!([])), of("sdb", contents)],
                "pool": {"data_profile": "raid1"}, "confirm_token": "t",
            }))
        };
        assert!(stick_plan_check(&two, &plan(json!(["ntfs \"Photos\" (4000 GB)"]))).is_some());
        assert!(stick_plan_check(&two, &plan(json!(["ntfs \"Other\" (4000 GB)"]))).is_none());
    }

    #[test]
    fn a_stick_pick_takes_the_contents_its_plan_names() {
        use crate::model::install::plan;
        let d = stick_home(false);
        let win = json!({"do": "delete", "loss": "windows",
            "confirm": ["live_stick_only", "popup", "stop", "last_chance"]});
        let p = stick_pick(&d, StickWay::Internal, "nvme0n1", &win).unwrap();
        assert!(p.disk.contents.is_empty());
        let body = stick_plan_body(&p);
        assert_eq!(body["data"], json!(["nvme0n1"]));
        assert_eq!(body["delete_os"], json!(["nvme0n1"]));
        assert_eq!(body["keep_running"], true);
        let erase = |name: &str, model: &str, bytes: u64| {
            plan(
                &json!({"erases": [{"name": name, "model": model, "size": "512 GB",
                "size_bytes": bytes, "contents": ["an operating system (Windows)"]}],
                "confirm_token": "ab"}),
            )
        };
        let (m, b) = (p.disk.model.clone(), p.disk.size_bytes);
        let ok = stick_plan_check(&p, &erase("nvme0n1", &m, b)).unwrap();
        assert_eq!(ok.disk.contents, ["an operating system (Windows)"]);
        // Kept for the plan after the password.
        assert_eq!(ok.token, "ab");
        assert!(stick_plan_check(&p, &erase("sda", &m, b)).is_none());
        assert!(stick_plan_check(&p, &erase("nvme0n1", "Other", b)).is_none());
        // An empty disk: contents must already match (here they do not).
        let e = stick_pick(&d, StickWay::Live, "sda", &json!({"do": "use"})).unwrap();
        let (m, b) = (e.disk.model.clone(), e.disk.size_bytes);
        assert!(stick_plan_check(&e, &erase("sda", &m, b)).is_none());
        assert!(stick_plan_body(&e).get("delete_os").is_none());
        // Destroying: only while the plan still finds an old archive there.
        let destroy = json!({"do": "destroy", "confirm": ["popup", "stop", "last_chance"]});
        let x = stick_pick(&d, StickWay::Live, "sdd", &destroy).unwrap();
        assert_eq!(stick_plan_body(&x)["destroy_archive"], json!(["sdd"]));
        let found = |what: &str| {
            plan(
                &json!({"erases": [{"name": "sdd", "model": x.disk.model, "size": "1 TB",
                "size_bytes": x.disk.size_bytes, "contents": [what]}], "confirm_token": "ab"}),
            )
        };
        assert!(stick_plan_check(&x, &found("an old ALP-Archive")).is_some());
        assert!(stick_plan_check(&x, &found("exfat \"Photos\" (1 TB)")).is_none());
        // A restore: nothing erased, that disk reopened.
        let r = stick_pick(&d, StickWay::Restore, "sdd", &json!({"do": "restore"})).unwrap();
        assert_eq!(stick_plan_body(&r)["reopen"], json!(["sdd"]));
        let fine = plan(&json!({"erases": [], "reopen": ["sdd"], "confirm_token": "ab"}));
        assert!(stick_plan_check(&r, &fine).is_some());
        assert!(stick_plan_check(&r, &erase("sdd", "", 1)).is_none());
    }
}
