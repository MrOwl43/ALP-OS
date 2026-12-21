// SPDX-License-Identifier: AGPL-3.0-or-later
//! The 0.3 disk cards (clickable demo 0.27, "Install ALP-OS" and "Where
//! your ALP-Archive will be created?"): what each card shows and which
//! button it has, from the disk rules alpd sends (`offers`). Pure, so the
//! rules for what may be deleted are tested here; `install.rs` draws it.
//!
//! The button never deletes: `delete` and `destroy` open the delete
//! wizard ([`crate::delete_wizard`]) with the action as alpd sent it.

use serde_json::Value;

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
}

impl Page {
    pub fn key(self) -> &'static str {
        match self {
            Page::FullSystem => "full_system",
            Page::FullArchive => "full_archive",
            Page::LiveArchive => "live_archive",
            Page::Portable => "portable",
            Page::Restore => "restore",
        }
    }
}

/// A small coloured label on a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chip {
    Recommended,
    Empty,
    FilesFound,
    HasWindows,
    HasMacOs,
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
            Chip::HasWindows => "Has Windows",
            Chip::HasMacOs => "macOS Found",
            Chip::OldArchive => "ALP-ARCHIVE",
            Chip::NotAvailable => "Not available",
        }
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
    pub title: String,
    /// `SSD`, `HDD`, `USB`, `Card` or empty.
    pub kind: String,
    pub size: String,
    pub chips: Vec<Chip>,
    pub buttons: Vec<Button>,
    /// Shown greyed with this reason key (`holds_windows`, ...).
    pub locked: Option<String>,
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
                    "Permanently deletes everything on this hard disk so ALP-OS can be installed. We will ask you to confirm."
                } else {
                    "Permanently deletes everything on this hard disk so it can keep your archive. We will ask you to confirm."
                },
                tone: Tone::Delete,
                action: a.clone(),
            }
        }
        "destroy" => Button {
            label: "Destroy ALP-Archive".into(),
            help: "Permanently destroys the old ALP-Archive so you can use this hard disk for a new one. We will ask you to confirm.",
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
        _ if does("use") => vec![Chip::Empty],
        _ if d.contents.is_empty() && o["show"] == "locked" => vec![Chip::NotAvailable],
        _ if d.contents.is_empty() => vec![Chip::Empty],
        _ => vec![Chip::FilesFound],
    }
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
    let mut out = Cards::default();
    for d in disks {
        if d.offers.is_null() || d.hidden(page.key()) {
            continue;
        }
        let card = Card {
            disk: d.name.clone(),
            title: if d.model.is_empty() {
                d.name.clone()
            } else {
                d.model.clone()
            },
            kind: kind_word(&d.kind),
            size: d.size.clone(),
            chips: chips(d, page),
            buttons: d
                .actions(page.key())
                .into_iter()
                .filter_map(|a| button(page, a))
                .collect(),
            locked: d.locked_why(page.key()).map(str::to_string),
        };
        if card.locked.is_some() || card.buttons.is_empty() {
            out.locked.push(card);
        } else if d.offers[page.key()]["group"] == "old_archives" {
            out.old_archives.push(card);
        } else {
            out.disks.push(card);
        }
    }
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
        out.disks[i].chips.insert(0, Chip::Recommended);
        // The recommended card comes first (demo 0.27).
        let c = out.disks.remove(i);
        out.disks.insert(0, c);
    }
    out
}

/// Actions the installer cannot carry out yet: left out of the real setup
/// (alp-installer has no way to wipe an old archive; it only opens one).
const NOT_YET: &[&str] = &["destroy"];

/// The cards of an archive page in the real setup: the disk chosen for
/// ALP-OS in step 1 is greyed ("already chosen for ALP-OS"; alp-installer
/// lists the disks before step 1, so it cannot say so itself), and
/// actions the installer cannot do yet ([`NOT_YET`]) are left out.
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
    let mut out = cards(&list, page);
    let by_name = |n: &str| list.iter().find(|d| d.name == n);
    for c in out.old_archives.iter_mut().chain(out.disks.iter_mut()) {
        let d = by_name(&c.disk);
        c.buttons.retain(|b| {
            !NOT_YET.iter().any(|n| b.action["do"] == *n)
                && d.is_some_and(|d| installer_takes(d, page, &b.action))
        });
    }
    // A card left without a button is greyed with the scan's reason.
    let (keep, gone): (Vec<Card>, Vec<Card>) =
        out.disks.into_iter().partition(|c| !c.buttons.is_empty());
    out.disks = keep;
    for mut c in gone {
        c.chips.retain(|ch| *ch != Chip::Recommended);
        c.locked = by_name(&c.disk)
            .and_then(|d| d.reason.as_ref().map(|r| r.0.clone()))
            .filter(|k| !k.is_empty())
            .or_else(|| Some("not_usable".into()));
        out.locked.push(c);
    }
    out
}

/// Whether alp-installer accepts this pick (the disk rules offer by what
/// was found on a disk; the installer also checks its size, its kind and
/// what it can open): the disk can hold ALP-OS or the archive, a Windows
/// or macOS delete was confirmed for it (`delete_os`), or it is an old
/// archive to open again. A pick it would refuse is not offered, so no
/// one goes through the delete screens for nothing.
fn installer_takes(d: &Disk, page: Page, action: &Value) -> bool {
    let os_delete =
        action["do"] == "delete" && matches!(action["loss"].as_str(), Some("windows" | "macos"));
    match (page, action["do"].as_str()) {
        (Page::FullSystem, Some("use" | "delete")) => d.can_be_system || os_delete,
        (_, Some("restore")) => d.reopenable,
        (_, Some("use" | "delete")) => d.can_be_data || os_delete,
        _ => true,
    }
}

/// "Add a second hard disk?" (demo 0.28, full install only): the other
/// empty disks inside the computer the archive could also use. Never a
/// USB disk, the first archive disk or the disk chosen for ALP-OS, and
/// never one that would need deleting.
pub fn second_disks(disks: &[Disk], first: &str, system: Option<&str>) -> Vec<Card> {
    cards_for(disks, Page::FullArchive, system)
        .disks
        .into_iter()
        .filter(|c| c.disk != first && c.kind != "USB" && c.kind != "Card")
        .filter(|c| !c.buttons.is_empty() && c.buttons.iter().all(|b| b.action["do"] == "use"))
        .map(|mut c| {
            c.chips.retain(|ch| *ch != Chip::Recommended);
            c
        })
        .collect()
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
    /// The disk whose Windows or macOS the person confirmed deleting in
    /// the wizard (`delete_os`; alp-installer refuses it for any other
    /// disk or page).
    pub delete_os: Option<String>,
}

/// The pick of `action` on `disk` (after the delete wizard, for a red
/// button). `None` for an action the setup does not carry out here.
pub fn picked(page: Page, disk: &str, action: &Value) -> Option<Picked> {
    let d = Some(disk.to_string());
    let os = matches!(action["loss"].as_str(), Some("windows" | "macos"));
    let delete_os = (action["do"] == "delete" && os).then(|| disk.to_string());
    Some(match (page, action["do"].as_str()?) {
        (Page::FullSystem, "use" | "delete") => Picked {
            system: d,
            delete_os,
            ..Picked::default()
        },
        (Page::FullArchive | Page::LiveArchive, "use" | "delete") => Picked {
            data: d,
            delete_os,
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
/// it only in scenario C).
pub const LIVE_INTERNAL: &str = "live_internal";
/// Greyed on "Keep ALP-Archive inside this computer": a disk plugged in
/// from outside (that is ALP-OS Live Archive).
pub const C_EXTERNAL: &str = "c_external";
/// Greyed everywhere on the stick: an encrypted old archive. Restoring it
/// from the stick would keep its key in the stick's unencrypted index or
/// hand out new words (ADR 0041 is not built yet).
pub const RESTORE_ENCRYPTED: &str = "restore_encrypted";

/// The cards of a stick way: alpd's `live_archive` (or `restore`) rules,
/// narrowed to that way's disks, with [`cards_for`]'s installer checks.
pub fn stick_cards(disks: &[Disk], way: StickWay) -> Cards {
    let page = way.page();
    let key = page.key();
    let mut list = disks.to_vec();
    for d in list.iter_mut() {
        if d.offers.is_null() || d.hidden(key) || d.locked_why(key).is_some() {
            continue;
        }
        let why = if d.reopenable {
            d.old_encrypted.then_some(RESTORE_ENCRYPTED)
        } else {
            match way {
                StickWay::Live if !d.usb => Some(LIVE_INTERNAL),
                StickWay::Internal if d.usb => Some(C_EXTERNAL),
                _ => None,
            }
        };
        if let Some(why) = why {
            d.offers[key] = serde_json::json!({"show": "locked", "why": why});
        }
    }
    cards_for(&list, page, None)
}

/// A card's answer in the stick's setup, before the password is sent: the
/// disk is erased and prepared (or opened again) only after "Ready to set
/// up". Any delete was confirmed in the delete wizard on the card, so that
/// page asks nothing more (owner 2026-12-15: nothing after Ready).
#[derive(Debug, Clone, PartialEq)]
pub struct StickPick {
    /// The disk as the card showed it: the fresh plan must name the same
    /// disk with the same contents ([`crate::model::install::plan_starts_unasked`]).
    pub disk: crate::model::place::Erasable,
    /// The card's title, for "Ready to set up".
    pub title: String,
    /// An old archive opened again (never erased).
    pub reopen: bool,
    /// Windows or macOS on it, deleting confirmed in the wizard
    /// (alp-installer's `--delete-os`).
    pub delete_os: bool,
    /// A disk inside the computer (scenario C).
    pub internal: bool,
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
    Some(StickPick {
        disk: crate::model::place::Erasable {
            disk: d.name.clone(),
            contents: d.contents.clone(),
            model: d.model.clone(),
            size_bytes: d.size_bytes,
        },
        title: card.title.clone(),
        reopen: p.reopen.is_some(),
        delete_os: p.delete_os.is_some(),
        internal: !d.usb,
    })
}

/// A sample (alp-installer's home fixture: Windows SSD inside, empty and
/// full hard disks, the start stick, an old archive), for the tests and
/// the preview page.
pub fn sample() -> Vec<Disk> {
    let wiz = serde_json::json!(["popup", "stop", "last_chance"]);
    let live = serde_json::json!(["live_stick_only", "popup", "stop", "last_chance"]);
    crate::model::install::disks(&serde_json::json!({"disks": [
        {"name": "nvme0n1", "model": "Internal disk", "kind": "ssd", "size": "512 GB",
         "usable": false, "contents": [], "offers": {
            "full_system": {"show": "pick", "group": "disks", "caution": "windows",
                "actions": [{"do": "delete", "loss": "windows", "confirm": wiz}]},
            "full_archive": {"show": "locked", "why": "holds_windows"},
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
        assert_eq!(c.disks[1].chips, [Chip::FilesFound]);
        assert_eq!(labels(&c.disks[1]), ["Delete files and use"]);
        assert!(c.disks[1].buttons[0].deletes());
        // Windows disk and the stick are greyed with their reason.
        let locked: Vec<_> = c
            .locked
            .iter()
            .map(|c| (c.disk.as_str(), c.locked.as_deref()))
            .collect();
        assert_eq!(
            locked,
            [
                ("nvme0n1", Some("holds_windows")),
                ("sdc", Some("start_stick"))
            ]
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
    fn real_setup_greys_the_system_disk_and_leaves_out_destroy() {
        let c = cards_for(&home(), Page::FullArchive, Some("sda"));
        let sda = c.locked.iter().find(|c| c.disk == "sda").unwrap();
        assert_eq!(sda.locked.as_deref(), Some("chosen_for_system"));
        assert!(c.disks.iter().all(|c| c.disk != "sda"));
        assert_eq!(labels(&c.old_archives[0]), ["Restore ALP-Archive"]);
        // Step 1 itself is unchanged.
        assert_eq!(
            cards_for(&home(), Page::FullSystem, Some("sda")),
            cards(&home(), Page::FullSystem)
        );
    }

    #[test]
    fn second_disk_only_other_empty_internal_disks() {
        let mut d = home();
        // Another empty hard disk, and an empty USB disk (never offered).
        let mut extra = d[1].clone();
        extra.name = "sde".into();
        let mut usb = d[1].clone();
        usb.name = "sdf".into();
        usb.kind = "usb".into();
        d.push(extra);
        d.push(usb);
        let names = |v: Vec<Card>| v.into_iter().map(|c| c.disk).collect::<Vec<_>>();
        assert_eq!(names(second_disks(&d, "sda", None)), ["sde"]);
        assert_eq!(names(second_disks(&d, "sde", None)), ["sda"]);
        // The disk for ALP-OS and disks that need deleting never count.
        assert!(second_disks(&d, "sde", Some("sda")).is_empty());
        assert!(second_disks(&home(), "sda", None).is_empty());
        assert!(second_disks(&d, "sda", None)[0].chips == [Chip::Empty]);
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
        let p = picked(Page::LiveArchive, "nvme0n1", &win).unwrap();
        assert_eq!(p.delete_os.as_deref(), Some("nvme0n1"));
        let p = picked(Page::FullArchive, "sdd", &json!({"do": "restore"})).unwrap();
        assert_eq!((p.reopen.as_deref(), p.data), (Some("sdd"), None));
        assert!(picked(Page::FullArchive, "sdd", &json!({"do": "destroy"})).is_none());
        assert!(picked(Page::Portable, "sdb", &json!({"do": "folder"})).is_none());
        assert!(picked(Page::FullSystem, "sdd", &json!({"do": "restore"})).is_none());
    }

    /// The home sample seen from the stick: the two hard disks plugged in
    /// (USB) and offered for an archive; the old archive unencrypted or not.
    fn stick_home(old_encrypted: bool) -> Vec<Disk> {
        let mut d = home();
        for x in d.iter_mut().filter(|x| x.name == "sda" || x.name == "sdb") {
            x.usb = true;
        }
        d[1].offers["live_archive"] = json!({"show": "pick", "group": "disks",
            "actions": [{"do": "use"}]});
        d[2].offers["live_archive"] = json!({"show": "pick", "group": "disks",
            "actions": [{"do": "delete", "loss": "files",
                "confirm": ["popup", "stop", "last_chance"]}]});
        d[2].can_be_data = true;
        d[4].offers["live_archive"] = json!({"show": "pick", "group": "old_archives",
            "actions": [{"do": "restore"}]});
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
        assert!(p.delete_os && p.internal && !p.reopen);
        assert_eq!(p.disk.disk, "nvme0n1");
    }

    #[test]
    fn a_stick_pick_needs_the_button_on_the_card() {
        let d = stick_home(false);
        let use_it = json!({"do": "use"});
        let p = stick_pick(&d, StickWay::Live, "sda", &use_it).unwrap();
        assert!(!p.delete_os && !p.reopen && !p.internal);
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
    fn the_stick_restores_only_an_unencrypted_old_archive() {
        let restore = json!({"do": "restore"});
        let plain = stick_home(false);
        let c = stick_cards(&plain, StickWay::Restore);
        assert_eq!(labels(&c.old_archives[0]), ["Restore ALP-Archive"]);
        let p = stick_pick(&plain, StickWay::Restore, "sdd", &restore).unwrap();
        assert!(p.reopen && !p.delete_os);
        let enc = stick_home(true);
        for way in [StickWay::Restore, StickWay::Live, StickWay::Internal] {
            let c = stick_cards(&enc, way);
            assert!(c.old_archives.is_empty(), "{way:?}");
            assert_eq!(locked_why(&c, "sdd").as_deref(), Some(RESTORE_ENCRYPTED));
            assert!(stick_pick(&enc, way, "sdd", &restore).is_none());
        }
        // An alpd that does not say counts as encrypted.
        let old = install::disks(&json!({"disks": [{"name": "sdd", "usable": false,
            "reopenable": true}]}));
        assert!(old[0].old_encrypted);
    }
}
