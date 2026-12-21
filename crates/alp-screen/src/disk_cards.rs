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
         "usable": true, "contents": [], "offers": {
            "full_system": {"show": "pick", "group": "disks", "actions": [{"do": "use"}]},
            "full_archive": {"show": "pick", "group": "disks", "actions": [{"do": "use"}]},
            "restore": {"show": "hidden"}}},
        {"name": "sdb", "model": "WD Elements", "kind": "hdd", "size": "4 TB",
         "usable": true, "contents": ["ntfs \"Photos\" (4000 GB)"], "offers": {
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
}
