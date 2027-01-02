// SPDX-License-Identifier: AGPL-3.0-or-later
//! Where setting up stopped: what was deleted until then, and the one way
//! on. The page says both after every failure.

use crate::i18n::Texts;
use crate::plan_view::Gone;

/// What it was doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The disks were not prepared. `asked`: the answers about them are here.
    Disks { asked: bool },
    /// The archive was not made on the disks that are ready.
    Pool { one_missing: bool },
    /// ALP-OS is on the computer, its archive could not be prepared.
    Prepare,
    /// Everything is ready, only the end was not taken on.
    End,
    /// An installation that takes the open archive along.
    Kept { written: bool },
}

/// The button of the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// The disks are asked for once more.
    Choose,
    Again,
    /// Again, or without the disk that is lost.
    Without,
}

impl Stop {
    pub fn way(self) -> Way {
        match self {
            Stop::Disks { asked: true } | Stop::Prepare | Stop::Kept { written: true } => {
                Way::Choose
            }
            Stop::Pool { one_missing: true } => Way::Without,
            Stop::Disks { asked: false }
            | Stop::Pool { one_missing: false }
            | Stop::End
            // Nothing was written: the same disks are still good.
            | Stop::Kept { written: false } => Way::Again,
        }
    }
}

impl Way {
    /// The words of the button.
    pub fn key(self) -> &'static str {
        match self {
            Way::Choose => "stopped.choose",
            Way::Again | Way::Without => "common.tryagain",
        }
    }
}

/// "Nothing was deleted.", or what was.
pub fn deleted(t: &Texts, gone: &[&Gone]) -> String {
    if gone.is_empty() {
        return t.t("restorefail.sub");
    }
    let what: Vec<String> = gone.iter().map(|g| g.what(t)).collect();
    t.fill("stopped.deleted", &[("what", &what.join(", "))])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drive_icons::System;
    use crate::plan_view::Loss;

    #[test]
    fn a_stopped_page_has_the_button_that_helps() {
        for (stop, way) in [
            (Stop::Disks { asked: true }, Way::Choose),
            (Stop::Disks { asked: false }, Way::Again),
            (Stop::Pool { one_missing: false }, Way::Again),
            (Stop::Pool { one_missing: true }, Way::Without),
            (Stop::Prepare, Way::Choose),
            (Stop::End, Way::Again),
            (Stop::Kept { written: false }, Way::Again),
            // The disk is not what was agreed to any more.
            (Stop::Kept { written: true }, Way::Choose),
        ] {
            assert_eq!(stop.way(), way, "{stop:?}");
        }
    }

    #[test]
    fn it_says_what_was_deleted() {
        let t = Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        let gone = |loss, name: &str| Gone {
            disk: "x".into(),
            model: "x".into(),
            loss,
            name: name.into(),
        };
        let windows = gone(Loss::Os(System::Windows), "internal disk (512 GB)");
        let files = gone(Loss::Files, "WD Elements (4 TB)");
        assert_eq!(deleted(&t, &[]), "Nothing was deleted.");
        assert_eq!(
            deleted(&t, &[&windows, &files]),
            "Already deleted: Windows and all files on the internal disk (512 GB), \
             all files on the WD Elements (4 TB)."
        );
        for way in [Way::Choose, Way::Again, Way::Without] {
            assert!(t.get(way.key()).is_some(), "{way:?}");
        }
    }
}
