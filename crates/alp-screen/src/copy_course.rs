// SPDX-License-Identifier: AGPL-3.0-or-later
//! Where the Import and the Export page are on their way: reading a disk,
//! choosing, copying, one disk after the other, and the card at the end.
//! alpd does one thing at a time and says with each state which copy it is
//! about (`look` of Import, `number` of Export), so a copy that was over
//! between two states is not missed, and an end is told once. Pure model, no
//! GTK.

use std::collections::VecDeque;

use serde_json::Value;

use crate::copy_view::{Copy, End, Phase};

/// A disk, and what is chosen on it (`null`: everything).
pub type Job = (String, Value);

/// What the page does after a new state.
#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    Nothing,
    /// Import: the disk is being read.
    Reading,
    /// Import: what is on the disk can be chosen from.
    Show,
    /// Import: the disk was read, and what was chosen on it is copied now.
    Start(Job),
    /// A copy is over. What was ticked on the disk `copied` is done; `read`
    /// is the next disk.
    Over {
        copied: Option<String>,
        read: Option<String>,
    },
}

/// The card over the files.
#[derive(Debug, Clone, PartialEq)]
pub enum Card {
    None,
    /// As it is: alpd is between two disks.
    Keep,
    Show(Box<Copy>),
}

#[derive(Debug, Clone)]
pub struct Course {
    phase: Phase,
    /// Which copy alpd speaks of, and the last one whose end was told here.
    number: u64,
    told: Option<u64>,
    now: Option<Copy>,
    /// Still to be copied; the first one is being read or copied.
    queue: VecDeque<Job>,
    /// A copy was asked for; alpd does not say yet that it runs.
    asked: bool,
    /// The copies of this import that ended, `now` among them when its number
    /// is the one told last.
    before: Option<Copy>,
    /// What a phone that was pulled out still owes.
    rest: Vec<Job>,
    /// The person has seen the end.
    seen: bool,
}

impl Default for Course {
    fn default() -> Self {
        Course {
            phase: Phase::None,
            number: 0,
            told: None,
            now: None,
            queue: VecDeque::new(),
            asked: false,
            before: None,
            rest: Vec::new(),
            seen: false,
        }
    }
}

impl Course {
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Something runs, or was asked for: no other disk, no other copy.
    pub fn busy(&self) -> bool {
        self.phase == Phase::Running || self.asked || !self.queue.is_empty()
    }

    /// The card of the end is on the page.
    pub fn at_end(&self) -> bool {
        let over = self.phase == Phase::Ended || self.before.is_some();
        over && !self.seen && !self.busy()
    }

    /// Is the page free to read a disk by itself?
    pub fn idle(&self) -> bool {
        !self.busy() && !self.at_end() && !matches!(self.phase, Phase::Looking(_))
    }

    /// alpd's state. `media`: the disk it is about.
    pub fn update(&mut self, phase: Phase, number: u64, media: &str, now: Option<Copy>) -> Next {
        (self.phase, self.number, self.now) = (phase, number, now);
        match phase {
            Phase::None => Next::Nothing,
            Phase::Looking(_) => Next::Reading,
            Phase::Running => {
                (self.asked, self.seen) = (false, false);
                Next::Nothing
            }
            Phase::Found => match self.queue.front() {
                None => Next::Show,
                Some((id, _)) if self.asked || id != media => Next::Nothing,
                Some(job) => {
                    self.asked = true;
                    Next::Start(job.clone())
                }
            },
            Phase::Ended if self.told == Some(number) => Next::Nothing,
            Phase::Ended => self.over(),
        }
    }

    /// A copy, or the look before one, ended.
    fn over(&mut self) -> Next {
        self.told = Some(self.number);
        (self.asked, self.seen) = (false, false);
        let Some(c) = self.now.clone() else {
            return Next::Nothing;
        };
        let good = c.end.as_ref().is_some_and(|e| e.why.is_none());
        if c.phone_gone() {
            self.rest = self.queue.iter().cloned().collect();
        }
        self.queue.pop_front();
        if !good {
            // Stop means all of it; what was not copied stays ticked.
            self.queue.clear();
        }
        let copied = c.media.first().filter(|_| good).cloned();
        self.before = Some(match self.before.take() {
            Some(b) => c.after(&b),
            None => c,
        });
        Next::Over {
            copied,
            read: self.queue.front().map(|j| j.0.clone()),
        }
    }

    pub fn card(&self) -> Card {
        if self.phase == Phase::Running || self.at_end() {
            Card::Show(Box::new(self.total()))
        } else if self.busy() {
            Card::Keep
        } else {
            Card::None
        }
    }

    /// All disks of this import together.
    fn total(&self) -> Copy {
        match (self.now.clone(), &self.before) {
            (Some(now), Some(b)) if self.phase == Phase::Running => now.after(b),
            (_, Some(b)) => b.clone(),
            (now, None) => now.unwrap_or_default(),
        }
    }

    /// The copy the card tells of, for its buttons.
    pub fn shown(&self) -> Option<Copy> {
        (self.before.is_some() || self.now.is_some()).then(|| self.total())
    }

    /// The person starts: these disks, one after the other. `found`: the disk
    /// whose list is on the page. `None`: nothing to do.
    pub fn begin(&mut self, jobs: Vec<Job>, found: &str) -> Option<Next> {
        self.before = None;
        self.rest.clear();
        self.queue = jobs.into();
        let (id, picked) = self.queue.front().cloned()?;
        // What a copy that ended had found is no list to copy from any more.
        Some(if self.phase == Phase::Found && id == found {
            self.asked = true;
            Next::Start((id, picked))
        } else {
            Next::Over {
                copied: None,
                read: Some(id),
            }
        })
    }

    /// Export: a copy is asked for.
    pub fn ask(&mut self) {
        (self.asked, self.before) = (true, None);
    }

    /// alpd refused: to read the next disk, or to copy. What was copied
    /// before it is told with the reason.
    pub fn refused(&mut self, key: &str, words: &str) {
        self.asked = false;
        self.queue.clear();
        if let Some(b) = self.before.as_mut().filter(|_| !self.seen) {
            b.end = Some(End {
                good: false,
                why: Some((key.into(), words.into())),
            });
        }
    }

    /// Stop. `true`: alpd has something to stop; else it was between two
    /// disks, and this was the end.
    pub fn stop(&mut self) -> bool {
        if self.phase == Phase::Running || self.asked {
            self.queue.truncate(1);
            return true;
        }
        self.refused("import.stopped", "");
        matches!(self.phase, Phase::Looking(_))
    }

    /// Nothing more is copied, and nothing was: the Secret folder closed, or
    /// another disk was chosen.
    pub fn drop_queue(&mut self) {
        self.queue.clear();
    }

    /// The card goes once its end was seen.
    pub fn forget_end(&mut self) {
        if self.queue.is_empty() && self.phase != Phase::Running && !self.asked {
            self.seen = true;
            self.before = None;
        }
    }

    /// A phone that was pulled out goes on from where it was.
    pub fn take_rest(&mut self) -> Vec<Job> {
        std::mem::take(&mut self.rest)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::i18n::Texts;

    fn t() -> Texts {
        Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap()
    }

    /// A page, and the alpd it listens to.
    struct Page(Course);

    impl Page {
        fn hears(&mut self, n: u64, media: &str, phase: &str, more: Value) -> Next {
            let mut v = json!({"phase": phase, "look": n, "media": media, "label": media});
            for (k, x) in more.as_object().into_iter().flatten() {
                v[k] = x.clone();
            }
            let s = json!({"media": [], "import": v});
            let copy = Copy::read(&t(), &s, true);
            let phase = crate::copy_view::phase(&s["import"]);
            self.0.update(phase, n, media, copy)
        }

        fn card(&self) -> Option<Copy> {
            match self.0.card() {
                Card::Show(c) => Some(*c),
                _ => None,
            }
        }

        fn ended(&self) -> String {
            self.card().map(|c| c.ended(&t())).unwrap_or_default()
        }

        /// The disk `a` is copied, `b` waits.
        fn at_second() -> Page {
            let mut p = Page(Course::default());
            assert_eq!(p.hears(1, "a", "found", json!({})), Next::Show);
            let jobs = vec![job("a"), job("b")];
            assert_eq!(p.0.begin(jobs, "a"), Some(Next::Start(job("a"))));
            assert_eq!(p.hears(1, "a", "running", json!({})), Next::Nothing);
            let over = p.hears(1, "a", "done", json!({"files": 3, "all_files": 3}));
            assert_eq!(over, reads(Some("a"), Some("b")));
            assert!(p.0.busy() && !p.0.at_end());
            assert_eq!(p.0.card(), Card::Keep);
            p
        }
    }

    fn job(id: &str) -> Job {
        (id.into(), json!([["+", id]]))
    }

    fn reads(copied: Option<&str>, read: Option<&str>) -> Next {
        Next::Over {
            copied: copied.map(Into::into),
            read: read.map(Into::into),
        }
    }

    #[test]
    fn two_disks_are_copied_one_after_the_other() {
        let mut p = Page::at_second();
        // The same end again is no other end.
        let again = p.hears(1, "a", "done", json!({"files": 3, "all_files": 3}));
        assert_eq!(again, Next::Nothing);
        assert_eq!(p.hears(2, "b", "looking", json!({})), Next::Reading);
        assert_eq!(p.0.card(), Card::Keep);
        assert_eq!(p.hears(2, "b", "found", json!({})), Next::Start(job("b")));
        assert_eq!(p.hears(2, "b", "found", json!({})), Next::Nothing);
        p.hears(2, "b", "running", json!({"files": 1, "all_files": 4}));
        assert_eq!(p.card().map(|c| (c.files, c.all)), Some((4, 7)));
        let over = p.hears(2, "b", "done", json!({"files": 4, "all_files": 4}));
        assert_eq!(over, reads(Some("b"), None));
        assert!(p.0.at_end());
        assert_eq!(p.ended(), "7 files imported");
        p.0.forget_end();
        assert!(p.0.idle() && p.0.card() == Card::None);
    }

    #[test]
    fn a_second_disk_that_cannot_be_read_ends_the_import() {
        // Refused at once: alpd still speaks of the first one.
        let mut p = Page::at_second();
        p.0.refused("media.gone", "This disk is not connected any more.");
        p.hears(1, "a", "done", json!({"files": 3, "all_files": 3}));
        assert!(p.0.at_end() && !p.0.busy());
        let c = p.card().unwrap();
        assert_eq!(c.ended(&t()), "This disk is not connected any more.");
        assert_eq!(c.files, 3, "the first disk counts once");
        // Or pulled out while it was read.
        let mut p = Page::at_second();
        p.hears(2, "b", "looking", json!({}));
        let gone = json!({"error": {"key": "import.unplugged", "message": "Unplugged."}});
        assert_eq!(p.hears(2, "b", "stopped", gone), reads(None, None));
        assert!(p.0.at_end() && !p.0.busy());
        assert_eq!(p.card().unwrap().files, 3);
        // The page goes on as before the import.
        p.0.forget_end();
        assert!(p.0.idle());
        assert_eq!(p.hears(3, "a", "found", json!({})), Next::Show);
    }

    #[test]
    fn stop_counts_between_two_disks_too() {
        let mut p = Page::at_second();
        assert!(!p.0.stop(), "alpd does nothing now");
        assert!(p.0.at_end());
        assert_eq!(p.ended(), "Stopped. 3 files are safe in your archive.");
        // alpd had begun to read the second one: its list stands under the
        // card.
        p.hears(2, "b", "looking", json!({}));
        assert_eq!(p.ended(), "Stopped. 3 files are safe in your archive.");
        assert_eq!(p.hears(2, "b", "found", json!({})), Next::Show);
        assert!(p.0.at_end());
        p.0.forget_end();
        assert!(p.0.idle() && p.0.card() == Card::None);
        // While the second one is read, alpd stops the look.
        let mut p = Page::at_second();
        p.hears(2, "b", "looking", json!({}));
        assert!(p.0.stop());
        let by_hand = json!({"error": {"key": "import.stopped", "message": "x"}});
        assert_eq!(p.hears(2, "b", "stopped", by_hand), reads(None, None));
        assert_eq!(p.ended(), "Stopped. 3 files are safe in your archive.");
        // While one is copied the others are not begun.
        let mut p = Page::at_second();
        p.hears(2, "b", "found", json!({}));
        p.hears(2, "b", "running", json!({}));
        assert!(p.0.stop());
    }

    #[test]
    fn a_copy_that_is_over_at_once_is_seen() {
        let mut p = Page(Course::default());
        p.hears(1, "a", "found", json!({}));
        p.0.begin(vec![job("a")], "a");
        assert!(p.0.busy());
        // No state ever said "running".
        let over = p.hears(1, "a", "done", json!({"files": 1, "all_files": 1}));
        assert_eq!(over, reads(Some("a"), None));
        assert!(p.0.at_end());
        // Export: the end before it is not its end.
        let mut e = Course::default();
        let end = |n| {
            let s = json!({"export": {"phase": "done", "number": n, "media": "x", "files": n}});
            Copy::read(&t(), &s, false)
        };
        e.update(Phase::Ended, 1, "x", end(1));
        e.forget_end();
        e.ask();
        assert_eq!(e.update(Phase::Ended, 1, "x", end(1)), Next::Nothing);
        assert!(e.busy());
        assert_eq!(
            e.update(Phase::Ended, 2, "x", end(2)),
            reads(Some("x"), None)
        );
        assert!(e.at_end() && !e.busy());
        assert_eq!(e.shown().map(|c| c.files), Some(2));
    }

    #[test]
    fn a_phone_goes_on_from_where_it_was_pulled_out() {
        let mut p = Page(Course::default());
        p.hears(1, "p", "found", json!({}));
        p.0.begin(vec![job("p"), job("b")], "p");
        let gone = json!({"phone": true, "files": 2, "all_files": 9,
            "error": {"key": "import.unplugged", "message": "x"}});
        p.hears(1, "p", "stopped", gone);
        assert!(p.0.at_end());
        let rest = p.0.take_rest();
        assert_eq!(rest, [job("p"), job("b")]);
        p.0.forget_end();
        assert_eq!(p.0.begin(rest, ""), Some(reads(None, Some("p"))));
    }

    #[test]
    fn nothing_chosen_starts_nothing() {
        let mut c = Course::default();
        assert_eq!(c.begin(Vec::new(), ""), None);
        assert!(!c.busy());
    }
}
