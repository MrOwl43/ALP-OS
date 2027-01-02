// SPDX-License-Identifier: AGPL-3.0-or-later
//! The rows of "Setting up ALP-OS." (demo 0.70 `build`): first one for each
//! disk that is deleted, then the disk, ALP-OS, the archive and the gallery.
//! A row never goes back to waiting: alpd is read once a second, and its
//! steps are finer than these.

use crate::i18n::Texts;
use crate::plan_view::Gone;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Wait,
    Now,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub words: String,
    pub state: State,
    /// A disk is deleted: the row is red.
    pub delete: bool,
    /// Quiet words after it.
    pub note: Option<String>,
}

/// What alpd does now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Now<'a> {
    /// The password is saved, or the installer starts.
    Start,
    /// The installer's job, with its key and its line.
    Job { key: &'a str, message: &'a str },
    /// The archive is made (or prepared on the installed disks).
    Archive,
    /// The archive is open.
    Done,
}

#[derive(Debug, Clone, Default)]
pub struct Making {
    gone: Vec<Gone>,
    /// The gallery is saved and the open archive closed before anything else.
    closes: bool,
    at: usize,
    /// A disk was written, or is now.
    began: bool,
}

/// The rows before the deleted disks, for an archive that comes along.
const CLOSE: [&str; 2] = ["build.save", "build.close"];
/// The rows after the deleted disks.
const ROWS: [&str; 4] = ["build.disk", "build.os", "build.archive", "build.gallery"];

impl Making {
    pub fn new(gone: Vec<Gone>) -> Self {
        Making {
            gone,
            ..Making::default()
        }
    }

    /// The archive that is open comes along to the installed system.
    pub fn keeping(gone: Vec<Gone>) -> Self {
        Making {
            closes: true,
            ..Making::new(gone)
        }
    }

    /// The rows before the first disk is deleted.
    fn first(&self) -> usize {
        if self.closes { CLOSE.len() } else { 0 }
    }

    /// The rows before the disk is prepared.
    fn before(&self) -> usize {
        self.first() + self.gone.len()
    }

    /// The same disks once more, from the first step.
    pub fn restart(&mut self) {
        (self.at, self.began) = (0, false);
    }

    /// Nothing was said yet.
    pub fn is_new(&self) -> bool {
        self.at == 0
    }

    pub fn now(&mut self, now: Now) {
        let n = self.before();
        let at = match now {
            Now::Start => 0,
            Now::Job { key, message } => match key {
                "install.partition" => self
                    .gone
                    .iter()
                    .position(|g| !g.model.is_empty() && message.contains(&g.model))
                    .map_or(n, |i| i + self.first()),
                "install.copy" | "install.seed" | "install.done" => n + 1,
                "install.start" | "install.save" => 0,
                "install.close" => self.first().saturating_sub(1),
                _ => self.first(),
            },
            Now::Archive => n + 2,
            Now::Done => n + 3,
        };
        self.at = self.at.max(at);
        self.began |= match now {
            Now::Start => false,
            Now::Job { key, .. } => matches!(
                key,
                "install.partition" | "install.copy" | "install.seed" | "install.done"
            ),
            Now::Archive | Now::Done => true,
        };
    }

    /// A disk was written: it is not what was agreed to any more.
    pub fn has_begun(&self) -> bool {
        self.began
    }

    /// What was deleted until now; a disk that is being deleted counts. Two
    /// disks of one model are told apart by nothing the installer says:
    /// both count.
    pub fn deleted(&self) -> Vec<&Gone> {
        let at = match self.at.checked_sub(self.first()) {
            Some(at) if self.began => at,
            _ => return Vec::new(),
        };
        let now = self.gone.get(at).map(|g| &g.model);
        self.gone
            .iter()
            .enumerate()
            .filter(|(i, g)| *i <= at || Some(&g.model) == now)
            .map(|(_, g)| g)
            .collect()
    }

    /// The rows of an installation from Settings: its archive is made once
    /// the computer starts from its own disk.
    pub fn installer_rows(&self, t: &Texts) -> Vec<Row> {
        let mut rows = self.rows(t);
        rows.truncate(self.before() + 2);
        rows
    }

    pub fn rows(&self, t: &Texts) -> Vec<Row> {
        let first = self.first();
        let closes = CLOSE.iter().take(first).map(|k| t.t(k));
        let gone = self
            .gone
            .iter()
            .map(|g| t.fill("build.delete", &[("what", &g.what(t))]));
        let n = self.before();
        closes
            .chain(gone)
            .chain(ROWS.iter().map(|k| t.t(k)))
            .enumerate()
            .map(|(i, words)| {
                let gallery = i == n + 3;
                let state = match i {
                    _ if i < self.at => State::Done,
                    // Nobody waits here for the gallery.
                    _ if i == self.at && !gallery => State::Now,
                    _ => State::Wait,
                };
                Row {
                    words,
                    state,
                    delete: (first..n).contains(&i),
                    note: gallery.then(|| t.t("build.gallery.note")),
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drive_icons::System;
    use crate::plan_view::Loss;

    fn t() -> Texts {
        Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap()
    }

    fn gone(model: &str, loss: Loss, name: &str) -> Gone {
        Gone {
            disk: "x".into(),
            model: model.into(),
            loss,
            name: name.into(),
        }
    }

    fn two() -> Making {
        Making::new(vec![
            gone(
                "Samsung 980",
                Loss::Os(System::Windows),
                "internal disk (512 GB)",
            ),
            gone("WD Elements", Loss::Files, "WD Elements (4 TB)"),
        ])
    }

    fn now(m: &Making) -> Option<usize> {
        m.rows(&t()).iter().position(|r| r.state == State::Now)
    }

    #[test]
    fn every_deleted_disk_has_its_row_before_the_others() {
        let rows = two().rows(&t());
        let words: Vec<&str> = rows.iter().map(|r| r.words.as_str()).collect();
        assert_eq!(
            words,
            [
                "Deleting Windows and all files on the internal disk (512 GB)",
                "Deleting all files on the WD Elements (4 TB)",
                "Preparing your disk",
                "Installing ALP-OS",
                "Creating your ALP-Archive",
                "Starting your gallery",
            ]
        );
        assert_eq!(two().installer_rows(&t()), rows[..4]);
        let red: Vec<bool> = rows.iter().map(|r| r.delete).collect();
        assert_eq!(red, [true, true, false, false, false, false]);
        assert_eq!(
            rows[5].note.as_deref(),
            Some("keeps going in the background")
        );
        assert_eq!(Making::default().rows(&t()).len(), 4);
    }

    #[test]
    fn the_rows_follow_the_installer_and_never_go_back() {
        let mut m = two();
        let job = |key, message| Now::Job { key, message };
        for (what, at) in [
            (Now::Start, Some(0)),
            (job("install.check", "Checking the disks again…"), Some(0)),
            (
                job("install.partition", "Preparing the disk Samsung 980…"),
                Some(0),
            ),
            (
                job("install.partition", "Preparing the disk WD Elements…"),
                Some(1),
            ),
            (job("install.copy", "x"), Some(3)),
            (job("install.partition", "Samsung 980"), Some(3)),
            (job("install.seed", "x"), Some(3)),
            (Now::Archive, Some(4)),
            (Now::Start, Some(4)),
            (Now::Done, None),
        ] {
            m.now(what);
            assert_eq!(now(&m), at, "{what:?}");
        }
        let rows = m.rows(&t());
        assert_eq!(rows[0].state, State::Done);
        assert_eq!(rows[5].state, State::Wait);
    }

    #[test]
    fn an_archive_that_comes_along_is_saved_and_closed_first() {
        let t = t();
        let mut m = Making::keeping(two().gone[..1].to_vec());
        let words: Vec<String> = m.installer_rows(&t).into_iter().map(|r| r.words).collect();
        assert_eq!(
            words,
            [
                "Saving your gallery",
                "Closing your ALP-Archive",
                "Deleting Windows and all files on the internal disk (512 GB)",
                "Preparing your disk",
                "Installing ALP-OS",
            ]
        );
        let red: Vec<bool> = m.installer_rows(&t).iter().map(|r| r.delete).collect();
        assert_eq!(red, [false, false, true, false, false]);
        for (key, message, at) in [
            ("install.start", "x", 0),
            ("install.save", "x", 0),
            ("install.close", "x", 1),
            ("install.check", "x", 2),
            ("install.partition", "Preparing the disk Samsung 980…", 2),
            ("install.partition", "x", 3),
            ("install.copy", "x", 4),
        ] {
            m.now(Now::Job { key, message });
            assert_eq!(now(&m), Some(at), "{key}");
        }
    }

    #[test]
    fn what_was_deleted_is_known_at_every_step() {
        let mut m = two();
        let gone = |m: &Making| -> Vec<String> {
            m.deleted().into_iter().map(|g| g.model.clone()).collect()
        };
        let job = |key, message| Now::Job { key, message };
        m.now(Now::Start);
        m.now(job("install.check", "Checking the disks again…"));
        assert!(gone(&m).is_empty(), "nothing is written before the check");
        m.now(job("install.partition", "Preparing the disk Samsung 980…"));
        assert_eq!(gone(&m), ["Samsung 980"]);
        m.now(job("install.partition", "Preparing the disk WD Elements…"));
        assert_eq!(gone(&m), ["Samsung 980", "WD Elements"]);
        m.now(Now::Archive);
        assert_eq!(gone(&m).len(), 2);

        let mut m = Making::new(vec![gone_twin(), gone_twin()]);
        m.now(job("install.partition", "Preparing the disk WD Elements…"));
        assert_eq!(m.deleted().len(), 2);

        let mut m = Making::keeping(two().gone);
        m.now(job("install.save", "x"));
        m.now(job("install.close", "x"));
        assert!(m.deleted().is_empty());
        m.now(job("install.partition", "Preparing the disk Samsung 980…"));
        assert_eq!(gone(&m), ["Samsung 980"]);
    }

    fn gone_twin() -> Gone {
        gone("WD Elements", Loss::Files, "WD Elements (4 TB)")
    }

    #[test]
    fn an_empty_disk_is_prepared_not_deleted() {
        let mut m = Making::default();
        m.now(Now::Job {
            key: "install.partition",
            message: "Preparing the disk WD Elements…",
        });
        assert_eq!(now(&m), Some(0));
        assert_eq!(m.rows(&t())[0].words, "Preparing your disk");
    }
}
