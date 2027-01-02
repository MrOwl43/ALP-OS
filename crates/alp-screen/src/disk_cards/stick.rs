// SPDX-License-Identifier: AGPL-3.0-or-later
//! The cards of the setup from the stick: where the archive goes while
//! ALP-OS stays on it, and what a click there asks alpd for.

use serde_json::Value;

use super::{Cards, Page, cards_for, picked};
use crate::drive_icons::System;
use crate::model::install::Disk;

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

/// Windows or macOS on the disk.
fn holds_desktop_os(d: &Disk) -> bool {
    matches!(System::on_disk(d), Some(System::Windows | System::MacOs))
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
                // Windows keeps no volume of a disk that has none: an empty
                // disk is as good as the one the system is deleted from.
                StickWay::Internal if !d.bare && os_inside.iter().any(|n| *n != d.name) => {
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
    pub disk: crate::model::install::Erasable,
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
    /// A restore: the other old archive disks of its kind that are
    /// connected.
    pub other_old: Vec<String>,
    /// Those of them that hold the same archive ([`StickPick::with_old`]).
    pub rest: Vec<String>,
    /// The person said that a disk of this old archive is lost: it opens
    /// only to look and to copy out (ADR 0041).
    pub without_lost: bool,
    /// The token of the plan this pick was checked with
    /// ([`stick_plan_check`]): only a plan with the same one may erase or
    /// open its disks without asking again.
    pub token: String,
}

/// The other disks with an old archive that could be one with the one on `d`.
fn other_old(disks: &[Disk], cards: &Cards, d: &Disk) -> Vec<String> {
    disks
        .iter()
        .filter(|o| o.reopenable && o.name != d.name)
        .filter(|o| o.old_encrypted == d.old_encrypted)
        .filter(|o| cards.old_archives.iter().any(|c| c.disk == o.name))
        .map(|o| o.name.clone())
        .collect()
}

impl StickPick {
    /// This restore on the disks as they are now: one that was missing may
    /// be connected since. Unchanged when its own disk is not among them
    /// (the plan finds that).
    pub fn seen_in(mut self, disks: &[Disk]) -> StickPick {
        let own = disks.iter().find(|d| erasable(d).which == self.disk.which);
        if let Some(d) = own.filter(|d| self.reopen && d.reopenable) {
            self.other_old = other_old(disks, &stick_cards(disks, StickWay::Restore), d);
        }
        self
    }

    /// This restore with every disk of its archive, as alpd found them
    /// (`archive/test-old`); `None` when one of them was not on the cards
    /// (the disks changed meanwhile). The plan it was checked with opened
    /// other disks, so it is to be checked again ([`stick_plan_check`]).
    pub fn with_old(mut self, names: &[String]) -> Option<StickPick> {
        if !self.reopen || !names.contains(&self.disk.which.name) {
            return None;
        }
        let rest = names.iter().filter(|n| **n != self.disk.which.name);
        self.rest = rest.cloned().collect();
        self.token.clear();
        let known = self.rest.iter().all(|n| self.other_old.contains(n));
        known.then_some(self)
    }

    /// The disks that are opened again.
    pub fn old_names(&self) -> Vec<String> {
        std::iter::once(self.disk.which.name.clone())
            .chain(self.rest.iter().cloned())
            .collect()
    }
}

fn erasable(d: &Disk) -> crate::model::install::Erasable {
    crate::model::install::Erasable {
        which: crate::model::install::Which {
            name: d.name.clone(),
            model: d.model.clone(),
            size_bytes: d.size_bytes,
            plugged: d.plugged.clone(),
        },
        contents: d.contents.clone(),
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
    let other_old = match reopen {
        true => other_old(disks, &cards, d),
        false => Vec::new(),
    };
    Some(StickPick {
        disk: erasable(d),
        reopen,
        delete_os: p.delete_os.into_iter().collect(),
        destroy: p.destroy.into_iter().collect(),
        internal: d.internal == Some(true),
        encrypted: reopen && d.old_encrypted,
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
    let disk = &p.disk.which.name;
    let mut v = serde_json::json!({"system": null, "keep_running": true});
    if p.reopen {
        v["data"] = serde_json::json!([]);
        v["reopen"] = serde_json::json!(p.old_names());
    } else {
        v["data"] = serde_json::json!([disk]);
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
        let token = plan.confirm_token.clone();
        return (!token.is_empty() && crate::model::install::reopens(plan, &p.old_names()))
            .then(|| StickPick { token, ..p.clone() });
    }
    let d = &p.disk.which.name;
    let mut out = p.clone();
    // What a confirmed delete takes is named only by the plan. An archive
    // that was confirmed must still be one, not another disk in its place.
    let planned = plan.erases.iter().find(|(n, ..)| n == d);
    if let Some((.., contents)) = planned
        && (p.delete_os.contains(d) || p.destroy.contains(d))
    {
        if p.destroy.contains(d) && !crate::model::install::is_old_archive(contents) {
            return None;
        }
        out.disk.contents.clone_from(contents);
    }
    out.token.clone_from(&plan.confirm_token);
    (plan.reopen.is_empty() && crate::model::install::plan_erases(plan, &out.disk)).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::super::Chip;
    use super::super::tests::{labels, stick_home};
    use super::*;
    use crate::model::install;
    use serde_json::json;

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
        assert_eq!(p.disk.which.name, "nvme0n1");
    }

    #[test]
    fn a_stick_pick_needs_the_button_on_the_card() {
        let d = stick_home(false);
        let use_it = json!({"do": "use"});
        let p = stick_pick(&d, StickWay::Live, "sda", &use_it).unwrap();
        assert!(p.delete_os.is_empty() && !p.reopen && !p.internal);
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
        // With no volume on it Windows keeps nothing of it.
        let mut bare = d.clone();
        bare.iter_mut()
            .filter(|x| x.name == "sde")
            .for_each(|x| x.bare = true);
        let c = stick_cards(&bare, StickWay::Internal);
        assert!(c.disks.iter().any(|c| c.disk == "sde"));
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
                // R07-1: the token of the picked disk alone is not the one
                // of the whole archive.
                let plan = |l: &[&str]| {
                    install::plan(&json!({"erases": [], "reopen": l, "confirm_token": "ab"}))
                };
                let p = stick_plan_check(&p, &plan(&[one])).unwrap();
                assert_eq!(p.token, "ab");
                let both = p.clone().with_old(&names(&["sdd", "sdf"])).unwrap();
                assert!(both.token.is_empty());
                let body = stick_plan_body(&both);
                assert_eq!(body["reopen"].as_array().unwrap().len(), 2);
                assert_eq!(body["data"], json!([]));
                let agreed = stick_plan_check(&both, &plan(&["sdf", "sdd"])).unwrap();
                // R06-4: kept for the plan after the password.
                assert_eq!(agreed.token, "ab");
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

    /// R09-A2: "Connect them all and try again" works: the disk that was
    /// missing at the click counts once it is there.
    #[test]
    fn a_disk_connected_after_the_click_joins_its_archive() {
        let alone = stick_home(true);
        let restore = json!({"do": "restore"});
        let p = stick_pick(&alone, StickWay::Restore, "sdd", &restore).unwrap();
        let both = ["sdd".to_string(), "sdf".to_string()];
        assert!(p.clone().with_old(&both).is_none());
        let mut now = alone.clone();
        let mut second = now.iter().find(|d| d.name == "sdd").unwrap().clone();
        second.name = "sdf".into();
        second.plugged = "9".into();
        now.push(second);
        let whole = p.clone().seen_in(&now).with_old(&both);
        assert_eq!(whole.map(|p| p.rest), Some(vec!["sdf".to_string()]));
        // Unplugged again, or its own disk was swapped: as before.
        assert!(p.clone().seen_in(&alone).with_old(&both).is_none());
        now[..alone.len()]
            .iter_mut()
            .for_each(|d| d.plugged = "x".into());
        assert!(p.clone().seen_in(&now).other_old.is_empty());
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
                "size_bytes": bytes, "plugged": p.disk.which.plugged,
                "contents": ["an operating system (Windows)"]}],
                "confirm_token": "ab"}),
            )
        };
        let (m, b) = (p.disk.which.model.clone(), p.disk.which.size_bytes);
        let ok = stick_plan_check(&p, &erase("nvme0n1", &m, b)).unwrap();
        assert_eq!(ok.disk.contents, ["an operating system (Windows)"]);
        // Kept for the plan after the password.
        assert_eq!(ok.token, "ab");
        assert!(stick_plan_check(&p, &erase("sda", &m, b)).is_none());
        assert!(stick_plan_check(&p, &erase("nvme0n1", "Other", b)).is_none());
        // An empty disk: contents must already match (here they do not).
        let e = stick_pick(&d, StickWay::Live, "sda", &json!({"do": "use"})).unwrap();
        let (m, b) = (e.disk.which.model.clone(), e.disk.which.size_bytes);
        assert!(stick_plan_check(&e, &erase("sda", &m, b)).is_none());
        assert!(stick_plan_body(&e).get("delete_os").is_none());
        // Destroying: only while the plan still finds an old archive there.
        let destroy = json!({"do": "destroy", "confirm": ["popup", "stop", "last_chance"]});
        let x = stick_pick(&d, StickWay::Live, "sdd", &destroy).unwrap();
        assert_eq!(stick_plan_body(&x)["destroy_archive"], json!(["sdd"]));
        let found = |what: &str| {
            plan(
                &json!({"erases": [{"name": "sdd", "model": x.disk.which.model, "size": "1 TB",
                "size_bytes": x.disk.which.size_bytes, "plugged": x.disk.which.plugged,
                "contents": [what]}], "confirm_token": "ab"}),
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
