// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Install on this computer" on a system that has its archive: the archive
//! comes along (`"keep_archive": true`, ADR 0109). alpd names its disks from
//! its own record, never the screen. Every one is read where it is open, then
//! the gallery is backed up and the archive closed, and only then the installer
//! starts; it refuses a disk in use, and a plan without one of them. The
//! installed system asks once for the password or the words. An install that
//! fails opens the archive here again.

use alp_live::fail::Fail;
use alp_live::pool::{self, NotKept};
use serde_json::{Value, json};

use super::bad;

/// The open archive, as an install needs it (`live_api_install.rs`).
pub(crate) trait Archive: Send + 'static {
    /// Nothing works on it. New work does not begin while an install holds it.
    fn free(&self) -> bool;
    /// What still copies, or shows its folders, ends.
    fn stop_copies(&self) -> bool;
    /// No photo arrives from now on; one that is on its way stays on the
    /// phone, which sends it again later.
    fn pause_uploads(&self) -> bool;
    /// A new backup of the gallery's database, with every photo in it.
    fn save_gallery(&self) -> bool;
    fn stop_gallery(&self) -> bool;
    fn close(&self) -> bool;
    /// The install did not end well: the archive is used here as before.
    fn open_again(&self);
}

/// Why the archive did not get ready for the installer. Nothing on any disk
/// was changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NotReady {
    /// Something still works on it.
    Busy,
    /// No new backup of the gallery: what came last would be missing there.
    Gallery,
}

impl NotReady {
    pub(super) fn code(self) -> &'static str {
        match self {
            NotReady::Gallery => "ALP-INST-413",
            NotReady::Busy => "ALP-INST-414",
        }
    }

    pub(super) fn words(self) -> &'static str {
        match self {
            NotReady::Gallery => {
                "The gallery could not be saved. Restart the gallery, then try again."
            }
            NotReady::Busy => {
                "ALP-OS is still working on your files. Wait until it is done, then try again."
            }
        }
    }
}

/// The answer when something works on the archive before it begins.
pub(crate) fn busy() -> Fail {
    Fail::new("install.keep_busy", NotReady::Busy.words())
}

/// What the page shows while the archive gets ready.
pub(super) const SAVE: (&str, &str) = ("install.save", "Saving your gallery…");
pub(super) const CLOSE: (&str, &str) = ("install.close", "Closing your ALP-Archive safely…");

/// Does `b` ask for it? Only with a disk for ALP-OS, and with no disks of
/// the screen's own choice for the archive. An old archive may be deleted
/// only where ALP-OS goes.
pub(super) fn asked(b: &Value) -> Result<bool, Fail> {
    match &b["keep_archive"] {
        Value::Null | Value::Bool(false) => return Ok(false),
        Value::Bool(true) => {}
        _ => return Err(bad("\"keep_archive\" is true or false.")),
    }
    let named = ["data", "reopen"].iter().any(|k| !b[*k].is_null());
    let system = &b["system"];
    let elsewhere = match &b["destroy_archive"] {
        Value::Null => false,
        Value::Array(all) => all.iter().any(|d| d != system),
        one => one != system,
    };
    if system.is_null() || named || elsewhere {
        return Err(bad("The archive that is open comes along with its disks."));
    }
    Ok(true)
}

/// `b` with the disks of the open archive, for the installer.
pub(super) fn with_disks(b: &Value) -> Result<Value, Fail> {
    let disks = pool::disks_to_keep().map_err(|e| refusal(&e))?;
    let mut b = b.clone();
    b["reopen"] = json!(disks);
    Ok(b)
}

fn refusal(e: &NotKept) -> Fail {
    match e {
        NotKept::NotOpen => Fail::new(
            "install.keep_closed",
            "Your ALP-Archive is not open. Connect its disk, then try again.",
        ),
        NotKept::Folder => Fail::new(
            "install.keep_folder",
            "This older kind of ALP-Archive cannot come along to this computer.",
        ),
        NotKept::NotWhole(why) => {
            eprintln!("alpd: install: the archive cannot come along: {why}");
            Fail::new(
                "install.keep_not_whole",
                "A disk of your ALP-Archive is missing. Connect all its disks, then try again.",
            )
        }
    }
}

/// Gets the archive ready, then runs `install`; whether that ended well. The
/// archive opens here again in every other case. `step`: what happens now.
pub(super) fn install(
    archive: &impl Archive,
    step: impl Fn((&str, &str)),
    install: impl FnOnce() -> bool,
) -> Result<bool, NotReady> {
    let r = ready(archive, step).map(|()| install());
    if r != Ok(true) {
        archive.open_again();
    }
    r
}

/// The order matters: the installed system brings the gallery back from the
/// backup, so nothing may arrive once that began.
fn ready(archive: &impl Archive, step: impl Fn((&str, &str))) -> Result<(), NotReady> {
    let must = |done: bool, what: &str, why: NotReady| {
        if !done {
            eprintln!("alpd: install: not started: {what}");
        }
        done.then_some(()).ok_or(why)
    };
    step(SAVE);
    must(archive.free(), "the archive is in use", NotReady::Busy)?;
    must(
        archive.stop_copies(),
        "files are still being copied",
        NotReady::Busy,
    )?;
    must(
        archive.pause_uploads(),
        "phone uploads could not be paused",
        NotReady::Gallery,
    )?;
    must(
        archive.save_gallery(),
        "the gallery has no new backup",
        NotReady::Gallery,
    )?;
    step(CLOSE);
    must(
        archive.stop_gallery(),
        "the photo service did not stop",
        NotReady::Busy,
    )?;
    must(archive.close(), "the archive did not close", NotReady::Busy)
}

#[cfg(test)]
pub(super) mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    #[test]
    fn the_screen_never_names_the_disks_of_the_archive() {
        let sys = json!({"system": "sda"});
        assert!(!asked(&sys).unwrap());
        let keep = json!({"system": "sda", "keep_archive": true});
        assert!(asked(&keep).unwrap());
        let old = json!({"system": "sda", "keep_archive": true, "destroy_archive": ["sda"]});
        assert!(asked(&old).unwrap(), "an old archive where ALP-OS goes");
        for (key, v) in [
            ("data", json!(["sdb"])),
            ("reopen", json!(["sdb"])),
            ("destroy_archive", json!("sdb")),
            ("destroy_archive", json!(["sda", "sdb"])),
            ("system", Value::Null),
            ("keep_archive", json!("yes")),
        ] {
            let mut b = keep.clone();
            b[key] = v;
            assert!(asked(&b).is_err(), "{key}");
        }
    }

    #[test]
    fn an_archive_that_is_not_open_stops_the_install() {
        // No archive on this machine.
        let e = with_disks(&json!({"system": "sda"})).unwrap_err();
        assert_eq!(e.key, "install.keep_closed");
        let e = refusal(&NotKept::NotWhole("x".into()));
        assert_eq!(e.key, "install.keep_not_whole");
        assert_eq!(refusal(&NotKept::Folder).key, "install.keep_folder");
    }

    /// Writes down what it is asked for; says no to `fails`.
    pub(crate) struct Fake {
        fails: &'static str,
        did: Arc<Mutex<Vec<&'static str>>>,
    }

    impl Fake {
        pub(crate) fn new(fails: &'static str) -> Self {
            Fake {
                fails,
                did: Arc::default(),
            }
        }

        fn does(&self, what: &'static str) -> bool {
            self.did.lock().unwrap().push(what);
            what != self.fails
        }
    }

    impl Archive for Fake {
        fn free(&self) -> bool {
            self.does("free")
        }
        fn stop_copies(&self) -> bool {
            self.does("copies")
        }
        fn pause_uploads(&self) -> bool {
            self.does("pause")
        }
        fn save_gallery(&self) -> bool {
            self.does("save")
        }
        fn stop_gallery(&self) -> bool {
            self.does("stop")
        }
        fn close(&self) -> bool {
            self.does("close")
        }
        fn open_again(&self) {
            self.does("open again");
        }
    }

    const ALL: [&str; 7] = [
        "free", "copies", "pause", "save", "stop", "close", "install",
    ];

    #[test]
    fn the_gallery_is_saved_after_the_last_upload_and_before_it_closes() {
        let a = Fake::new("");
        let steps = Mutex::new(Vec::new());
        let step = |(key, _): (&str, &str)| steps.lock().unwrap().push(key.to_string());
        assert_eq!(install(&a, step, || a.does("install")), Ok(true));
        assert_eq!(*a.did.lock().unwrap(), ALL, "and it stays closed");
        assert_eq!(*steps.lock().unwrap(), ["install.save", "install.close"]);
    }

    #[test]
    fn whatever_fails_nothing_after_it_runs_and_the_archive_opens_again() {
        for (i, fails) in ALL.into_iter().enumerate() {
            let a = Fake::new(fails);
            let r = install(&a, |_| {}, || a.does("install"));
            let why = match fails {
                "install" => Ok(false),
                "pause" | "save" => Err(NotReady::Gallery),
                _ => Err(NotReady::Busy),
            };
            assert_eq!(r, why, "{fails}");
            let mut did = ALL[..=i].to_vec();
            did.push("open again");
            assert_eq!(*a.did.lock().unwrap(), did, "{fails}");
        }
    }

    #[test]
    fn each_reason_says_what_the_catalog_says() {
        let all: toml::Table = include_str!("../../../../errors/catalog.toml")
            .parse()
            .unwrap();
        for why in [NotReady::Busy, NotReady::Gallery] {
            let e = &all[why.code()];
            let sentence = format!(
                "{}. {}",
                e["title"].as_str().unwrap(),
                e["action"].as_str().unwrap()
            );
            // The stopped page also says that nothing is lost.
            let said = format!("{} Nothing was erased or changed.", why.words());
            assert_eq!(said, sentence);
        }
        assert_eq!(busy().key, "install.keep_busy");
    }
}
