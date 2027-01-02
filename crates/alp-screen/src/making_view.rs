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
    /// How far a deletion is; these rows are red.
    pub percent: Option<u8>,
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
    at: usize,
}

/// The rows after the deleted disks.
const ROWS: [&str; 4] = ["build.disk", "build.os", "build.archive", "build.gallery"];

impl Making {
    pub fn new(gone: Vec<Gone>) -> Self {
        Making { gone, at: 0 }
    }

    /// Nothing was said yet.
    pub fn is_new(&self) -> bool {
        self.at == 0
    }

    pub fn now(&mut self, now: Now) {
        let n = self.gone.len();
        let at = match now {
            Now::Start => 0,
            Now::Job { key, message } => match key {
                "install.partition" => self
                    .gone
                    .iter()
                    .position(|g| !g.model.is_empty() && message.contains(&g.model))
                    .unwrap_or(n),
                "install.copy" | "install.seed" | "install.done" => n + 1,
                _ => 0,
            },
            Now::Archive => n + 2,
            Now::Done => n + 3,
        };
        self.at = self.at.max(at);
    }

    /// The rows of an installation from Settings: its archive is made once
    /// the computer starts from its own disk.
    pub fn installer_rows(&self, t: &Texts) -> Vec<Row> {
        let mut rows = self.rows(t);
        rows.truncate(self.gone.len() + 2);
        rows
    }

    pub fn rows(&self, t: &Texts) -> Vec<Row> {
        let gone = self
            .gone
            .iter()
            .map(|g| t.fill("build.delete", &[("what", &g.what(t))]));
        let n = self.gone.len();
        gone.chain(ROWS.iter().map(|k| t.t(k)))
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
                    percent: (i < n).then_some(if state == State::Done { 100 } else { 0 }),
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
        assert_eq!(rows[0].percent, Some(0));
        assert_eq!(rows[2].percent, None);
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
        assert_eq!(rows[0].percent, Some(100));
        assert_eq!(rows[5].state, State::Wait);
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
