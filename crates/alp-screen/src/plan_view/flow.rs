// SPDX-License-Identifier: AGPL-3.0-or-later
//! Where the person is in the setup's first pages, and what each answer
//! leads to (demo 0.70). Pure: `plan.rs` shows the page this says.

use serde_json::Value;

use super::{Agreed, Ask, Fits, For, Manual, Os, Plan, Run, Slot, Use};
use crate::disk_cards::{self, Card, Cards, Page, StickPick, StickWay};
use crate::model::install::Disk;

/// The pages of the plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    Welcome,
    /// "Where should ALP-OS run?"
    Run,
    Manual,
    /// "Your setup".
    Yours,
    /// The disk for ALP-OS, when no setup fits by itself.
    System,
    /// The disk for the archive.
    Archive,
    /// "Restore ALP-Archive".
    Restore,
    /// "Add a second hard disk?"
    Second,
}

/// The setup after the password was saved without an archive: only what
/// still fits that password is offered ([`disk_cards::same_kind`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Saved {
    /// A restore (or a new archive) was begun; `None`: neither.
    pub restore: Option<bool>,
    /// How the saved setup is protected; `None`: not settled.
    pub encrypted: Option<bool>,
}

/// What a pick on a card leads to.
#[derive(Clone, PartialEq)]
pub enum Picked {
    /// The next page.
    Go(At),
    /// An old archive is opened again, from the USB stick.
    Restore(Box<StickPick>),
    /// The disks changed meanwhile.
    Changed,
}

#[derive(Debug, Clone, Default)]
pub struct Flow {
    disks: Vec<Disk>,
    fits: Fits,
    /// What alpd suggests.
    best: Value,
    /// alpd has answered once.
    read: bool,
    picked_use: Option<Use>,
    picked_run: Option<Run>,
    /// Which answer the lists are for, while there is no plan yet.
    system: Option<Os>,
    manual: Manual,
    plan: Option<Plan>,
    agreed: Agreed,
    /// The disk inside for which the person read that ALP-OS keeps starting
    /// from the stick.
    told: Option<String>,
    saved: Option<Saved>,
    /// The answer "Ready to set up" shows, while one of its lines is changed.
    ready: Option<(Plan, Agreed)>,
    at: Option<At>,
    came: Vec<At>,
    /// "Install on this computer" of Settings: this computer has its archive
    /// and its password already, so only the two disks are asked for.
    settings: bool,
}

impl Flow {
    pub fn at(&self) -> At {
        self.at.unwrap_or(At::Welcome)
    }

    pub fn disks(&self) -> &[Disk] {
        &self.disks
    }

    pub fn fits(&self) -> &Fits {
        &self.fits
    }

    pub fn best(&self) -> &Value {
        &self.best
    }

    pub fn read(&self) -> bool {
        self.read
    }

    pub fn plan(&self) -> Option<&Plan> {
        self.plan.as_ref()
    }

    pub fn agreed(&self) -> &Agreed {
        &self.agreed
    }

    pub fn manual(&self) -> &Manual {
        &self.manual
    }

    pub fn saved(&self) -> Option<Saved> {
        self.saved
    }

    pub fn what(&self) -> Use {
        self.picked_use.unwrap_or_else(|| self.fits.recommended())
    }

    pub fn run(&self) -> Run {
        self.picked_run.unwrap_or_else(|| self.fits.run())
    }

    /// Everything as at the first start, but for the disks.
    pub fn restart(&mut self) {
        *self = Flow {
            disks: std::mem::take(&mut self.disks),
            fits: std::mem::take(&mut self.fits),
            best: std::mem::take(&mut self.best),
            read: self.read,
            ..Flow::default()
        };
    }

    /// "Install on this computer" from Settings.
    pub fn install(&mut self) {
        self.restart();
        self.settings = true;
        self.picked_use = Some(Use::Archive);
        self.picked_run = Some(Run::Inside);
        self.at = Some(At::System);
    }

    pub fn is_from_settings(&self) -> bool {
        self.settings
    }

    /// From Settings, with an archive whose disks are not here: an
    /// installation now would leave it behind. `w`: alpd's state.
    pub fn misses_archive(&self, w: &Value) -> bool {
        let set_up = !matches!(w["archive"]["state"].as_str(), None | Some("none"));
        self.settings && set_up && super::own(&self.disks).next().is_none()
    }

    /// The disks as they are now. An answer that is no longer possible is
    /// asked again; one that is, stays.
    pub fn now(&mut self, disks: Vec<Disk>, best: &Value) {
        self.fits = super::fits(&disks, best);
        self.best = best.clone();
        self.disks = disks;
        self.read = true;
        self.manual.only_possible(&self.disks, Slot::System);
        let Some(p) = self.plan.clone() else { return };
        if super::possible(&self.disks, &p) {
            self.agreed.keep(&self.disks, &p);
            return;
        }
        // A second disk that went leaves a whole setup behind.
        let one = Plan { second: None, ..p };
        if super::possible(&self.disks, &one) {
            self.agreed.keep(&self.disks, &one);
            self.plan = Some(one);
            return;
        }
        self.plan = None;
        self.agreed.clear();
        if matches!(self.at(), At::Yours | At::Second) {
            self.back_to(&[At::Manual, At::Run, At::Welcome]);
        }
    }

    fn back_to(&mut self, any: &[At]) {
        while let Some(at) = self.came.pop() {
            if any.contains(&at) {
                self.at = Some(at);
                return;
            }
        }
        self.at = Some(match self.settings {
            true => At::System,
            false => At::Welcome,
        });
    }

    /// Opens a page; Back returns to the one that showed.
    pub fn open(&mut self, at: At) {
        // The same page is never twice on the way.
        if let Some(i) = self.came.iter().position(|p| *p == at) {
            self.came.truncate(i);
        } else if self.at() != at {
            self.came.push(self.at());
        }
        self.at = Some(at);
        if matches!(at, At::Welcome | At::Run | At::Manual) {
            self.agreed.clear();
            self.told = None;
        }
    }

    /// Whether the page has a way back.
    pub fn has_back(&self) -> bool {
        !self.came.is_empty() || self.ready.is_some() || self.settings
    }

    /// `false`: back to "Ready to set up", with its answer as it was, or to
    /// Settings.
    pub fn back(&mut self) -> bool {
        let Some(at) = self.came.pop() else {
            if let Some((p, agreed)) = self.ready.take() {
                self.plan = Some(p);
                self.agreed = agreed;
            }
            return false;
        };
        self.at = Some(at);
        if matches!(at, At::Welcome | At::Run | At::Manual) {
            self.agreed.clear();
            self.told = None;
        }
        true
    }

    /// A card of Welcome. Pressed again it goes on.
    pub fn pick_use(&mut self, u: Use) {
        if self.picked_use.replace(u) == Some(u) {
            self.go_on();
        }
    }

    /// A card of "Where should ALP-OS run?"; pressed again it goes on.
    pub fn pick_run(&mut self, r: Run) {
        if self.picked_run.replace(r) == Some(r) {
            self.go_on();
        }
    }

    pub fn pick_manual(&mut self, slot: Slot, disk: Option<&str>) {
        self.manual.pick(&self.disks, slot, disk);
    }

    /// Continue on Welcome, "Where should ALP-OS run?" and "Manual
    /// installation".
    pub fn go_on(&mut self) {
        let (what, run) = (self.what(), self.run());
        match self.at() {
            At::Welcome if what == Use::Archive => {
                self.picked_use = Some(what);
                self.open(At::Run);
            }
            At::Welcome | At::Run => self.propose(what, run),
            At::Manual => {
                if let Some(p) = self.manual.plan() {
                    self.show(p);
                }
            }
            _ => {}
        }
    }

    /// The setup that fits the answer, or its lists.
    fn propose(&mut self, what: Use, run: Run) {
        if let Some(p) = self.fits.plan(what, run) {
            self.show(p);
            return;
        }
        self.plan = None;
        let full = what == Use::Archive && run == Run::Inside;
        self.system = (!full).then_some(Os::Stick);
        self.open(if full { At::System } else { At::Archive });
    }

    /// The archive goes on the empty disk inside while ALP-OS stays on the
    /// stick: that is said once. A disk that is not empty says it before its
    /// other warnings.
    pub fn stick_notice(&self) -> Option<Card> {
        let p = self.plan.as_ref().filter(|p| p.os == Os::Stick)?;
        let d = self.disks.iter().find(|d| d.name == p.archive)?;
        let card = super::archive_card(&self.disks, &p.os, &p.archive)?;
        let empty = super::Loss::of(&card.buttons.first()?.action).is_none();
        let told = self.told.as_ref() == Some(&p.archive);
        (d.internal == Some(true) && empty && !told).then_some(card)
    }

    pub fn told(&mut self) {
        self.told = self.plan.as_ref().map(|p| p.archive.clone());
    }

    /// "Your setup" with this plan.
    pub fn show(&mut self, p: Plan) {
        self.agreed.keep(&self.disks, &p);
        self.plan = Some(p);
        self.open(At::Yours);
    }

    /// "Change" beside ALP-OS, and beside ALP-Archive.
    pub fn change_system(&mut self) {
        if self.settings {
            self.open(At::System);
        } else if self.came.contains(&At::Manual) {
            self.open(At::Manual);
        } else {
            self.open(At::Welcome);
            self.came.clear();
        }
    }

    pub fn change_archive(&mut self) {
        if self.came.contains(&At::Manual) {
            self.open(At::Manual);
        } else {
            self.open(At::Archive);
        }
    }

    /// Where ALP-OS goes, as far as it is known.
    pub fn os(&self) -> Option<&Os> {
        self.plan.as_ref().map(|p| &p.os).or(self.system.as_ref())
    }

    /// The disks of the lists, as the saved password still allows them.
    fn offered(&self, way: StickWay) -> Vec<Disk> {
        match self.saved {
            // After an old archive that did not open, a new one can be made.
            Some(s) => {
                let reopen = s.restore.filter(|r| !r || way == StickWay::Restore);
                disk_cards::same_kind(&self.disks, way, reopen, s.encrypted)
            }
            None => self.disks.clone(),
        }
    }

    /// The cards of the list that shows, and the page they are drawn as.
    pub fn cards(&self) -> (Cards, Page) {
        match self.at() {
            At::System => (
                disk_cards::cards_for(&self.disks, Page::FullSystem, None),
                Page::FullSystem,
            ),
            At::Restore => (
                disk_cards::stick_cards(&self.offered(StickWay::Restore), StickWay::Restore),
                Page::Restore,
            ),
            _ => match self.os() {
                Some(Os::Disk(s)) => {
                    let mut c = disk_cards::cards_for(&self.disks, Page::FullArchive, Some(s));
                    // An old archive is opened from the stick only.
                    c.only_new();
                    (c, Page::FullArchive)
                }
                _ => (self.stick_cards(), Page::LiveArchive),
            },
        }
    }

    /// From the stick every disk can hold the archive, the one inside too:
    /// not when the person keeps what is on this computer.
    fn stick_cards(&self) -> Cards {
        let live = disk_cards::stick_cards(&self.offered(StickWay::Live), StickWay::Live);
        let keep = self.saved.is_none()
            && self.what() == Use::Keep
            && !self.came.contains(&At::Manual)
            && self.fits.os.is_some();
        if keep {
            return live;
        }
        let inside = disk_cards::stick_cards(&self.offered(StickWay::Internal), StickWay::Internal);
        let is_inside = |c: &Card| {
            let d = self.disks.iter().find(|d| d.name == c.disk);
            d.is_some_and(|d| d.internal == Some(true))
        };
        let both = |a: Vec<Card>, b: Vec<Card>| -> Vec<Card> {
            let (b, a) = (b.into_iter(), a.into_iter());
            b.filter(&is_inside)
                .chain(a.filter(|c| !is_inside(c)))
                .collect()
        };
        Cards {
            old_archives: both(live.old_archives, inside.old_archives),
            disks: both(live.disks, inside.disks),
            locked: both(live.locked, inside.locked),
        }
    }

    /// A card's button, its warnings gone through (`card`: as it showed).
    pub fn pick_card(&mut self, card: &Card, action: &Value) -> Picked {
        if action["do"] == "restore" && !self.settings {
            return self.restore(&card.disk);
        }
        let d = card.disk.as_str();
        let ask = |what: For| {
            super::Loss::of(action).map(|loss| Ask {
                what,
                card: card.clone(),
                action: action.clone(),
                loss,
            })
        };
        if self.at() == At::System {
            self.agreed.clear();
            if let Some(a) = ask(For::System) {
                self.agreed.add(&a);
            }
            // The archive that is open here comes along: nothing is left to
            // choose.
            if self.settings
                && let Some(p) = Plan::keeping(&self.disks, d)
            {
                self.show(p);
                return Picked::Go(At::Yours);
            }
            self.system = Some(Os::Disk(d.into()));
            self.plan = None;
            self.open(At::Archive);
            return Picked::Go(At::Archive);
        }
        let Some(os) = self.os().cloned() else {
            return Picked::Changed;
        };
        let p = Plan::of(os, d);
        if !super::possible(&self.disks, &p) {
            return Picked::Changed;
        }
        if let Some(a) = ask(For::Archive) {
            self.agreed.add(&a);
        }
        self.show(p);
        Picked::Go(At::Yours)
    }

    fn restore(&self, disk: &str) -> Picked {
        let disks = self.offered(StickWay::Restore);
        let cards = disk_cards::stick_cards(&disks, StickWay::Restore);
        let action = cards
            .old_archives
            .iter()
            .find(|c| c.disk == disk)
            .and_then(|c| c.buttons.iter().find(|b| b.action["do"] == "restore"))
            .map(|b| b.action.clone());
        match action.and_then(|a| disk_cards::stick_pick(&disks, StickWay::Restore, disk, &a)) {
            Some(p) => Picked::Restore(Box::new(p)),
            None => Picked::Changed,
        }
    }

    /// Every warning of the button on "Your setup" was gone through.
    pub fn agree(&mut self, ask: &Ask) {
        self.agreed.add(ask);
    }

    /// The answer of "Add a second hard disk?"; what is on the disk was
    /// agreed to when it was picked.
    pub fn second(&mut self, disk: Option<(String, bool)>, agreed: Option<&Ask>) {
        let Some(p) = self.plan.clone() else { return };
        if let Some(a) = agreed {
            self.agreed.add(a);
        }
        self.show(Plan { second: disk, ..p });
    }

    /// The warnings of a disk picked as the second one.
    pub fn second_ask(&self, disk: &str) -> Option<Ask> {
        let p = self.plan.as_ref()?;
        let card = super::second_cards(&self.disks, p)
            .into_iter()
            .find(|c| c.disk == disk)?;
        let action = card.buttons.first()?.action.clone();
        let loss = super::Loss::of(&action)?;
        Some(Ask {
            what: For::Second,
            card,
            action,
            loss,
        })
    }

    /// The password is saved and there is no archive: its disk, or an old
    /// archive, is asked for again.
    pub fn after_password(&mut self, saved: Saved) {
        self.plan = None;
        self.agreed.clear();
        self.came.clear();
        self.system = Some(Os::Stick);
        self.saved = Some(saved);
        self.at = Some(At::Archive);
        if saved.restore == Some(true) {
            self.open(At::Restore);
        }
    }

    /// A line of "Ready to set up" is changed: the page of the answer, with
    /// the cards as they were picked.
    pub fn from_ready(&mut self, at: At) {
        self.ready = self.plan.clone().map(|p| (p, self.agreed.clone()));
        self.came.clear();
        self.at = Some(at);
    }

    /// The answer was taken on: nothing to go back to but this page.
    pub fn done(&mut self) {
        self.ready = None;
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{full, home, laptop, with_own};
    use super::*;
    use serde_json::json;

    fn flow() -> Flow {
        let mut f = Flow::default();
        f.now(home(), &laptop());
        f
    }

    fn card(f: &Flow, disk: &str) -> Card {
        let (c, _) = f.cards();
        c.disks
            .into_iter()
            .chain(c.old_archives)
            .find(|c| c.disk == disk)
            .unwrap()
    }

    #[test]
    fn keeping_windows_goes_straight_to_your_setup() {
        let mut f = flow();
        assert_eq!(
            (f.at(), f.what(), f.has_back()),
            (At::Welcome, Use::Keep, false)
        );
        f.go_on();
        assert_eq!(f.at(), At::Yours);
        assert_eq!(f.plan(), Some(&Plan::of(Os::Stick, "sda")));
        f.back();
        assert_eq!(f.at(), At::Welcome);
    }

    #[test]
    fn a_card_pressed_twice_goes_on() {
        let mut f = flow();
        f.pick_use(Use::Archive);
        assert_eq!(f.at(), At::Welcome);
        f.pick_use(Use::Archive);
        assert_eq!(f.at(), At::Run);
        f.pick_run(Run::Inside);
        f.pick_run(Run::Inside);
        assert_eq!(f.at(), At::Yours);
        assert_eq!(f.plan(), Some(&full("nvme0n1", "sda")));
    }

    /// The deletes agreed to are asked again once the person is back where
    /// the disks are chosen.
    #[test]
    fn going_back_forgets_what_was_agreed_to() {
        let mut f = flow();
        f.pick_use(Use::Archive);
        f.go_on();
        f.pick_run(Run::Inside);
        f.go_on();
        let p = f.plan().cloned().unwrap();
        let ask = super::super::ask_for(f.disks(), &p, f.agreed()).unwrap();
        f.agree(&ask);
        assert_eq!(super::super::ask_for(f.disks(), &p, f.agreed()), None);
        // A list of disks keeps them.
        f.change_archive();
        assert_eq!(f.at(), At::Archive);
        f.back();
        assert_eq!(super::super::ask_for(f.disks(), &p, f.agreed()), None);
        f.back();
        assert_eq!(f.at(), At::Run);
        assert!(super::super::ask_for(f.disks(), &p, f.agreed()).is_some());
    }

    #[test]
    fn an_empty_disk_inside_says_once_that_the_stick_stays() {
        let mut disks = home();
        // The disk inside after Windows was deleted from it elsewhere.
        let empty = disks.iter_mut().find(|d| d.name == "nvme0n1").unwrap();
        empty.contents.clear();
        empty.can_be_data = true;
        empty.offers =
            json!({"live_archive": {"show": "pick", "group": "disks", "actions": [{"do": "use"}]}});
        let mut f = Flow::default();
        f.now(disks, &laptop());
        f.show(Plan::of(Os::Stick, "nvme0n1"));
        assert_eq!(f.stick_notice().unwrap().disk, "nvme0n1");
        f.told();
        assert_eq!(f.stick_notice(), None);
        // One with Windows on it says it on its own pages, an outside one
        // never.
        for (disks, d) in [(home(), "nvme0n1"), (home(), "sda")] {
            f.now(disks, &laptop());
            f.show(Plan::of(Os::Stick, d));
            assert_eq!(f.stick_notice(), None, "{d}");
        }
    }

    #[test]
    fn change_goes_back_to_manual_only_from_there() {
        let mut f = flow();
        f.go_on();
        f.change_system();
        assert_eq!((f.at(), f.has_back()), (At::Welcome, false));
        f.open(At::Manual);
        f.pick_manual(Slot::System, None);
        f.pick_manual(Slot::Archive, Some("sda"));
        f.go_on();
        assert_eq!(f.at(), At::Yours);
        f.change_archive();
        assert_eq!(f.at(), At::Manual);
        assert_eq!(f.manual().archive.as_deref(), Some("sda"));
        f.back();
        assert_eq!(f.at(), At::Welcome);
    }

    #[test]
    fn a_line_of_ready_opens_its_page_and_back_changes_nothing() {
        let mut f = flow();
        f.pick_use(Use::Archive);
        f.go_on();
        f.go_on();
        let p = f.plan().cloned().unwrap();
        while let Some(a) = super::super::ask_for(f.disks(), &p, f.agreed()) {
            f.agree(&a);
        }
        f.from_ready(At::Welcome);
        assert_eq!(
            (f.at(), f.what(), f.has_back()),
            (At::Welcome, Use::Archive, true)
        );
        f.go_on();
        assert!(f.back());
        assert!(!f.back());
        assert_eq!(f.plan(), Some(&p));
        assert_eq!(super::super::ask_for(f.disks(), &p, f.agreed()), None);
    }

    #[test]
    fn no_setup_that_fits_opens_the_lists() {
        let mut f = Flow::default();
        f.now(home(), &Value::Null);
        f.pick_use(Use::Keep);
        f.go_on();
        assert_eq!(f.at(), At::Archive);
        // The computer keeps what it has: its own disk is not offered.
        let (c, page) = f.cards();
        assert_eq!(page, Page::LiveArchive);
        assert!(c.disks.iter().all(|c| c.disk != "nvme0n1"));
        let sda = card(&f, "sda");
        let a = sda.buttons[0].action.clone();
        assert!(f.pick_card(&sda, &a) == Picked::Go(At::Yours));
        assert_eq!(f.plan().unwrap().os, Os::Stick);

        let mut f = Flow::default();
        f.now(home(), &Value::Null);
        f.pick_use(Use::Archive);
        f.go_on();
        f.pick_run(Run::Inside);
        f.go_on();
        assert_eq!(f.at(), At::System);
        let c = card(&f, "nvme0n1");
        let a = c.buttons[0].action.clone();
        assert!(f.pick_card(&c, &a) == Picked::Go(At::Archive));
        let c = card(&f, "sda");
        let a = c.buttons[0].action.clone();
        assert!(f.pick_card(&c, &a) == Picked::Go(At::Yours));
        assert_eq!(f.plan(), Some(&full("nvme0n1", "sda")));
        // Both warnings were gone through on the cards.
        let p = f.plan().cloned().unwrap();
        assert_eq!(super::super::ask_for(f.disks(), &p, f.agreed()), None);
    }

    /// From the stick the disk inside can hold the archive too.
    #[test]
    fn the_archive_list_has_the_disk_inside_only_when_it_may_be_deleted() {
        let mut f = flow();
        f.pick_use(Use::Archive);
        f.go_on();
        f.pick_run(Run::Stick);
        f.go_on();
        f.change_archive();
        let (c, _) = f.cards();
        assert_eq!(c.disks.iter().filter(|c| c.disk == "nvme0n1").count(), 1);
        assert_eq!(c.disks.iter().filter(|c| c.disk == "sda").count(), 1);
    }

    #[test]
    fn a_disk_that_went_is_asked_for_again() {
        let mut f = flow();
        f.go_on();
        assert_eq!(f.at(), At::Yours);
        let left: Vec<Disk> = home().into_iter().filter(|d| d.name != "sda").collect();
        f.now(left, &Value::Null);
        assert_eq!((f.at(), f.plan()), (At::Welcome, None));
    }

    #[test]
    fn a_restore_runs_from_the_stick_in_every_list() {
        let mut f = flow();
        let old = home().into_iter().find(|d| d.reopenable).unwrap().name;
        f.open(At::Restore);
        let c = card(&f, &old);
        let a = c.buttons[0].action.clone();
        assert!(matches!(f.pick_card(&c, &a), Picked::Restore(p) if p.reopen));
    }

    #[test]
    fn after_the_password_only_the_same_kind_is_offered() {
        let mut f = flow();
        f.after_password(Saved {
            restore: Some(false),
            encrypted: Some(false),
        });
        assert_eq!((f.at(), f.has_back()), (At::Archive, false));
        let (c, _) = f.cards();
        let all = c.disks.iter().chain(&c.old_archives);
        assert!(
            all.flat_map(|c| &c.buttons)
                .all(|b| b.action["do"] != "restore")
        );
    }

    /// An old archive that did not open: another one is chosen, or Back
    /// leads to the disks for a new one.
    #[test]
    fn after_a_failed_restore_nobody_is_stuck() {
        let mut f = flow();
        let old = home().into_iter().find(|d| d.reopenable).unwrap();
        f.after_password(Saved {
            restore: Some(true),
            encrypted: Some(old.old_encrypted),
        });
        assert_eq!((f.at(), f.has_back()), (At::Restore, true));
        let does = |f: &Flow, what: &str| {
            let (c, _) = f.cards();
            let mut all = c.disks.into_iter().chain(c.old_archives);
            all.any(|c| c.buttons.iter().any(|b| b.action["do"] == what))
        };
        assert!(does(&f, "restore") && !does(&f, "use"));
        assert!(f.back());
        assert_eq!((f.at(), f.has_back()), (At::Archive, false));
        assert!(does(&f, "use") || does(&f, "delete"));
    }

    /// An old archive is opened from the stick: the list of an installation
    /// on this computer only deletes it.
    #[test]
    fn a_full_installation_offers_no_restore() {
        let mut f = flow();
        f.open(At::System);
        f.system = Some(Os::Disk("nvme0n1".into()));
        f.open(At::Archive);
        let (c, page) = f.cards();
        assert_eq!(page, Page::FullArchive);
        let all: Vec<&Card> = c.disks.iter().chain(&c.old_archives).collect();
        assert!(!all.is_empty());
        let mut buttons = all.iter().flat_map(|c| &c.buttons);
        assert!(buttons.all(|b| b.action["do"] != "restore"));
    }

    /// G41: the archive that is open comes along, so only the disk for
    /// ALP-OS is asked for.
    #[test]
    fn from_settings_an_open_archive_comes_along() {
        let mut f = Flow::default();
        f.now(with_own(), &laptop());
        f.install();
        let (cards, _) = f.cards();
        assert!(cards.disks.iter().all(|c| c.disk != "sda"));
        let greyed = cards.locked.iter().find(|c| c.disk == "sda").unwrap();
        assert_eq!(greyed.locked.as_deref(), Some("this_archive"));
        let c = card(&f, "nvme0n1");
        let a = c.buttons[0].action.clone();
        assert!(f.pick_card(&c, &a) == Picked::Go(At::Yours));
        assert_eq!(f.plan(), Plan::keeping(f.disks(), "nvme0n1").as_ref());
        f.change_system();
        assert_eq!(f.at(), At::System);
        // Its disk was pulled out: asked again, never a new archive.
        let w = json!({"archive": {"state": "missing"}});
        assert!(!f.misses_archive(&w));
        let mut gone = with_own();
        gone.retain(|d| d.name != "sda");
        f.now(gone, &Value::Null);
        assert_eq!((f.at(), f.plan()), (At::System, None));
        assert!(f.misses_archive(&w));
        assert!(!f.misses_archive(&json!({"archive": {"state": "none"}})));
    }

    /// The only disk inside is the archive's: nothing to put ALP-OS on.
    #[test]
    fn a_computer_whose_disk_is_the_archive_offers_nothing() {
        let mut disks = with_own();
        disks.retain(|d| d.name == "sda");
        let mut f = Flow::default();
        f.now(disks, &Value::Null);
        f.install();
        let (cards, _) = f.cards();
        assert!(cards.disks.is_empty() && cards.old_archives.is_empty());
        assert_eq!(cards.locked.len(), 1);
    }

    #[test]
    fn from_settings_only_the_two_disks_are_asked_for() {
        let mut f = flow();
        f.install();
        assert_eq!(f.at(), At::System);
        assert!(f.has_back() && !f.back(), "Back leaves for Settings");
        let (cards, page) = f.cards();
        assert_eq!(page, Page::FullSystem);
        let c = cards.disks.iter().find(|c| c.disk == "nvme0n1").unwrap();
        let a = c.buttons[0].action.clone();
        assert!(f.pick_card(c, &a) == Picked::Go(At::Archive));
        // Its own archive is there already: an old one is not opened here.
        let (cards, _) = f.cards();
        assert!(cards.old_archives.is_empty() && !cards.disks.is_empty());
        let all = cards.disks.iter().flat_map(|c| &c.buttons);
        assert!(all.clone().count() > 0 && all.clone().all(|b| b.action["do"] != "restore"));
        let c = cards.disks.iter().find(|c| c.disk == "sda").unwrap();
        let a = c.buttons[0].action.clone();
        assert!(f.pick_card(c, &a) == Picked::Go(At::Yours));
        f.change_system();
        assert_eq!(f.at(), At::System);
        // Its disk went: the two are asked for again, never Welcome.
        f.now(Vec::new(), &Value::Null);
        assert_eq!(f.at(), At::System);
    }
}
