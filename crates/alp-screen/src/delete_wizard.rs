// SPDX-License-Identifier: AGPL-3.0-or-later
//! The delete wizard (demo 0.70, ADR 0105): before anything on a disk is
//! deleted, the person sees, in order, the screens alpd's disk rules list
//! for that button (`offers.<page>.actions[].confirm` from
//! `install/disks`):
//!
//! 1. `live_stick_only` (the archive on the computer's own disk, ALP-OS on
//!    the stick): "This computer needs the ALP-OS USB stick to start",
//!    Cancel / "I understand. Continue".
//! 2. `popup`: "WINDOWS found on this hard disk" (or FILES, ALP-ARCHIVE),
//!    Cancel / Delete. For a disk without an operating system this is the
//!    only one.
//! 3. `stop`: the STOP sign, "If you're unsure what you're doing, it's time
//!    to click Cancel.", Cancel / Continue.
//! 4. `last_chance`: two ticks, then the slide (or hold Enter); Cancel.
//!
//! Cancel on any screen leaves the disk untouched and goes back to the
//! disk list. Nothing is confirmed again after "Ready to set up". This
//! module is the logic only; the GTK pages draw [`Page`] and call
//! [`Wizard::next`] / [`Wizard::tick`].

use serde_json::Value;

use crate::drive_icons::{Drive, Kind, System, with_system};
use crate::pictures::Computer;
use crate::pictures::last::Source;

/// What the screens say is deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Loss {
    Os(System),
    Files,
    OldArchive,
    /// An ALP-OS that does not run now, and any ALP-Archive beside it.
    OldAlpOs,
    /// Settings > Backup Disk: the disk has the marks of this system, which
    /// may be on it or not (a disk with files only).
    FromSystem(&'static str),
    /// Encrypted by another system: ALP-OS cannot say what is in it.
    Encrypted,
    Unknown,
    /// Settings > Gallery > Empty the recycle bin (demo 0.31): how many
    /// photos and videos are in it (`None`: not known).
    PhotoTrash(Option<u64>),
    /// Settings > Advanced > Destroy archive (demo 0.48).
    Archive,
}

/// How the archive is deleted (demo 0.48, ADR 0097).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// Every byte is written over: hours.
    Safe,
    /// The disk is emptied: about a minute.
    Quick,
}

impl Way {
    /// The word of `POST reset`.
    pub fn word(self) -> &'static str {
        match self {
            Way::Safe => "safe",
            Way::Quick => "quick",
        }
    }
}

/// The two ways LAST CHANCE! offers when the archive is deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// How long the safe way takes on these disks, about.
    pub safe_secs: u64,
    /// The archive is encrypted: the quick way destroys its keys.
    pub encrypted: bool,
    /// More than one disk.
    pub many: bool,
    /// Disks of the archive that are not connected, so not deleted.
    pub missing: String,
}

impl Choice {
    /// Title, time and text of one way.
    pub fn words(&self, way: Way) -> (&'static str, String, &'static str) {
        match way {
            Way::Safe => (
                "Safe delete",
                format!(
                    "Can take several hours. {}: {}.",
                    if self.many {
                        "These disks"
                    } else {
                        "This disk"
                    },
                    about_time(self.safe_secs)
                ),
                if self.many {
                    "Writes over the whole disks, so old photos are very hard to bring back. The computer must stay on until it ends."
                } else {
                    "Writes over the whole disk, so old photos are very hard to bring back. The computer must stay on until it ends."
                },
            ),
            Way::Quick => (
                "Quick delete",
                "About a minute.".into(),
                match (self.encrypted, self.many) {
                    (true, _) => {
                        "Destroys the key of your encrypted archive, so its photos cannot be opened any more, not even with the recovery words."
                    }
                    (false, false) => {
                        "The disk is empty and ready to use again. It is not written over, so someone with special recovery tools could still find old photos."
                    }
                    (false, true) => {
                        "The disks are empty and ready to use again. They are not written over, so someone with special recovery tools could still find old photos."
                    }
                },
            ),
        }
    }
}

/// "about 5 hours", "about 20 minutes", "about a minute".
pub fn about_time(secs: u64) -> String {
    let mins = secs.div_ceil(60);
    match mins {
        0 | 1 => "about a minute".into(),
        2..90 => format!("about {mins} minutes"),
        _ => format!("about {} hours", (mins + 30) / 60),
    }
}

impl Loss {
    /// From the offer's `loss` (`windows`, `macos`, `alp_os`, `files`,
    /// `old_archive`, `encrypted`, `unknown`); `destroy` actions have none and lose an
    /// old archive.
    pub fn from_offer(action: &Value) -> Loss {
        match (action["do"].as_str(), action["loss"].as_str()) {
            (Some("destroy"), _) => Loss::OldArchive,
            (_, Some("alp_os")) => Loss::OldAlpOs,
            (_, Some("files")) => Loss::Files,
            (_, Some("old_archive")) => Loss::OldArchive,
            (_, Some("encrypted")) => Loss::Encrypted,
            (_, Some(word)) => System::parse(word).map_or(Loss::Unknown, Loss::Os),
            _ => Loss::Unknown,
        }
    }
}

/// The line of the warning for one disk of an old archive of several
/// (`archive_share` of a disk, or of `disks/format/estimate`; ADR 0103):
/// its other disks by the names of their cards. `None`: nothing to say.
pub fn archive_line(share: &Value) -> Option<String> {
    let others: Vec<String> = share["others"]
        .as_array()?
        .iter()
        .map(|o| {
            let word = |k: &str| o[k].as_str().unwrap_or_default();
            let name = Some(word("model")).filter(|m| !m.is_empty());
            let serial = match word("serial_end") {
                "" => String::new(),
                end => format!(", serial number ending in {end}"),
            };
            let name = name.unwrap_or(word("name"));
            format!("{name} ({}{serial})", word("size"))
        })
        .collect();
    let named = others.join(" and ");
    if share["sure"] != true {
        return (!others.is_empty())
            .then(|| format!("This disk may be part of the same ALP-Archive as {named}."));
    }
    let known = others.len() as u64 + 1;
    let all = share["disks"].as_u64().unwrap_or(known).max(known);
    let count = match all {
        2 => "two".to_string(),
        3 => "three".into(),
        4 => "four".into(),
        n => n.to_string(),
    };
    let rest = match (others.len() as u64, all) {
        (0, 2) => "The other one is not connected.".to_string(),
        (0, _) => "The others are not connected.".into(),
        (1, 2) => format!("The other one is {named}."),
        (1, _) => format!("Another one is {named}."),
        (n, all) if n + 1 == all => format!("The others are {named}."),
        _ => format!("Others are {named}."),
    };
    Some(format!(
        "This disk is part of an ALP-Archive of {count} disks. {rest}"
    ))
}

/// One screen of the wizard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    LiveStickOnly,
    Popup,
    Stop,
    LastChance,
}

impl Page {
    fn parse(s: &str) -> Option<Page> {
        match s {
            "live_stick_only" => Some(Page::LiveStickOnly),
            "popup" => Some(Page::Popup),
            "stop" => Some(Page::Stop),
            "last_chance" => Some(Page::LastChance),
            _ => None,
        }
    }
}

/// Where the wizard is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Showing(Page),
    /// Every screen confirmed: the disk may be deleted now.
    Confirmed,
    /// Cancel: nothing happens to the disk.
    Cancelled,
}

/// The wizard for one delete button.
#[derive(Debug, Clone)]
pub struct Wizard {
    pages: Vec<Page>,
    at: usize,
    state: State,
    /// The two ticks on LAST CHANCE!
    pub understood: bool,
    pub not_my_backup: bool,
    pub loss: Loss,
    /// The disk as the page before named it, with its size: "the internal
    /// disk (512 GB)", "WD Elements (4 TB)".
    pub disk: String,
    /// The disk is not deleted to install ALP-OS on it (Settings > Disks,
    /// owner 2026-12-21, demo 0.28; a disk for the archive): the popup says
    /// the operating system is deleted "from this hard disk", not "to
    /// install ALP-OS here", and STOP says "everything on" the disk.
    pub whole_disk: bool,
    /// What the disk is, for the pictures.
    pub drive: Drive,
    /// Deleting the archive: the two ways, and the one chosen (none at
    /// first).
    pub choice: Option<Choice>,
    pub way: Option<Way>,
    /// The popup's last line: the old archive's other disks
    /// ([`archive_line`]).
    pub archive: Option<String>,
}

impl Wizard {
    fn of_archive(pages: Vec<Page>, disks: &str) -> Wizard {
        Wizard {
            state: State::Showing(pages[0]),
            pages,
            at: 0,
            understood: false,
            not_my_backup: false,
            loss: Loss::Archive,
            disk: disks.to_string(),
            whole_disk: true,
            drive: Drive::new(Kind::Hdd, true),
            choice: None,
            way: None,
            archive: None,
        }
    }

    /// Destroy archive, first screen: STOP! alone. alpd then says which
    /// disks it would erase and how long that takes, for
    /// [`Wizard::archive_last`].
    pub fn archive_stop(disks: &str) -> Wizard {
        Wizard::of_archive(vec![Page::Stop], disks)
    }

    /// Destroy archive, second screen: LAST CHANCE! with the two ways.
    pub fn archive_last(disks: &str, choice: Choice) -> Wizard {
        let mut w = Wizard::of_archive(vec![Page::LastChance], disks);
        w.choice = Some(choice);
        w
    }

    /// Only that ALP-OS keeps starting from the stick: the archive goes on
    /// the empty disk inside, and nothing is deleted.
    pub fn stick_notice(disk: &str) -> Wizard {
        let mut w = Wizard::of_archive(vec![Page::LiveStickOnly], disk);
        w.loss = Loss::Files;
        w
    }

    /// From one action of an offer. Refuses (None) an action whose confirm
    /// list names an unknown screen, or ends before LAST CHANCE! for more
    /// than files, an old archive or an encrypted disk.
    pub fn from_offer(action: &Value, disk: &str) -> Option<Wizard> {
        let pages: Vec<Page> = action["confirm"]
            .as_array()?
            .iter()
            .map(|p| p.as_str().and_then(Page::parse))
            .collect::<Option<_>>()?;
        let loss = Loss::from_offer(action);
        let whole = match pages.last() {
            Some(Page::LastChance) => true,
            // Never one question for a system, or for what nobody knows.
            Some(Page::Popup) => {
                matches!(loss, Loss::Files | Loss::OldArchive | Loss::Encrypted)
            }
            _ => false,
        };
        if !whole {
            return None;
        }
        Some(Wizard {
            state: State::Showing(pages[0]),
            pages,
            at: 0,
            understood: false,
            not_my_backup: false,
            loss,
            disk: disk.to_string(),
            whole_disk: false,
            drive: Drive::new(Kind::Hdd, false),
            choice: None,
            way: None,
            archive: None,
        })
    }

    /// Settings > Disks > Delete on a disk whose format warnings (alpd's
    /// `disks/format/estimate`) say it holds an operating system: the same
    /// three screens as the setup (popup, STOP!, LAST CHANCE!). `None`
    /// when the warnings name no operating system, or name anything else
    /// too (an archive, photos not yet in it: the format page lists those
    /// losses), or `photos_at_risk`. alpd's `windows` warning also comes
    /// from a lone EFI start-up partition, so STOP says "everything on"
    /// the disk ([`Wizard::what`]), never only the system.
    pub fn for_settings(warnings: &[String], photos_at_risk: bool, disk: &str) -> Option<Wizard> {
        const OS: [&str; 3] = ["windows", "bitlocker", "system"];
        if photos_at_risk || warnings.iter().any(|w| !OS.contains(&w.as_str())) {
            return None;
        }
        let has = |w: &str| warnings.iter().any(|x| x == w);
        let loss = if has("windows") || has("bitlocker") {
            "windows"
        } else if has("system") {
            "unknown"
        } else {
            return None;
        };
        let action = serde_json::json!({"do": "delete", "loss": loss,
            "confirm": ["popup", "stop", "last_chance"]});
        let mut w = Wizard::from_offer(&action, disk)?;
        w.whole_disk = true;
        Some(w)
    }

    /// Settings > Gallery > Empty the recycle bin (demo 0.31): the popup,
    /// STOP! and LAST CHANCE!, then the ALP-OS Password.
    pub fn photo_trash(count: Option<u64>) -> Wizard {
        let action = serde_json::json!({"do": "delete",
            "confirm": ["popup", "stop", "last_chance"]});
        let mut w = Wizard::from_offer(&action, "").unwrap_or_else(|| unreachable!());
        w.loss = Loss::PhotoTrash(count);
        w.whole_disk = true;
        w
    }

    /// The recycle bin, not a disk.
    pub fn is_trash(&self) -> bool {
        matches!(self.loss, Loss::PhotoTrash(_))
    }

    /// "all 12 photos and videos in the recycle bin".
    fn trash_words(n: Option<u64>) -> String {
        match n {
            Some(1) => "the 1 file in the recycle bin".into(),
            Some(n) => format!("all {n} files in the recycle bin"),
            None => "all files in the recycle bin".into(),
        }
    }

    /// The second tick of LAST CHANCE!
    pub fn tick_two(&self) -> &'static str {
        if self.is_trash() {
            text::TICK_TRASH_CHECKED
        } else if self.loss == Loss::Archive {
            text::TICK_RIGHT_DISK
        } else {
            text::TICK_NOT_BACKUP
        }
    }

    /// The last line of STOP, for the recycle bin.
    pub fn stop_more(&self) -> Option<&'static str> {
        self.is_trash().then_some(text::STOP_TRASH)
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// The forward button of the current page (Continue, Delete, the
    /// slide). On LAST CHANCE! it only works with both ticks.
    pub fn next(&mut self) {
        let State::Showing(p) = self.state else {
            return;
        };
        if p == Page::LastChance && !self.can_slide() {
            return;
        }
        self.at += 1;
        self.state = match self.pages.get(self.at) {
            Some(p) => State::Showing(*p),
            None => State::Confirmed,
        };
    }

    /// Cancel or Back, on any page.
    pub fn cancel(&mut self) {
        if matches!(self.state, State::Showing(_)) {
            self.state = State::Cancelled;
        }
    }

    /// Both ticks of LAST CHANCE! are set, and a way is chosen where there
    /// are two: the slide is enabled.
    pub fn can_slide(&self) -> bool {
        self.understood && self.not_my_backup && (self.choice.is_none() || self.way.is_some())
    }

    /// The sentence of LAST CHANCE!, heavier words between two `*`.
    pub fn last_words(&self) -> String {
        if self.loss == Loss::Archive {
            return format!(
                "You are about to delete *your ALP-Archive* on {} and all ALP-OS settings. *This cannot be undone!*",
                self.disk_marked()
            );
        }
        format!(
            "You are about to delete {}. *This cannot be undone!*",
            self.what_marked()
        )
    }

    /// What is deleted, for "You are about to DELETE …" (plain text; the
    /// page makes the disk name bold).
    pub fn what(&self) -> String {
        match &self.loss {
            Loss::Os(_) if self.whole_disk => format!("everything on {}", self.disk),
            Loss::Os(os) => format!("{} from {}", os.name(), self.disk),
            Loss::Files => format!("all files on {}", self.disk),
            Loss::OldArchive => format!("the old ALP-Archive on {}", self.disk),
            Loss::OldAlpOs => format!("the old ALP-OS system and any ALP-Archive on {}", self.disk),
            Loss::FromSystem(_) | Loss::Encrypted | Loss::Unknown => {
                format!("everything on {}", self.disk)
            }
            Loss::PhotoTrash(n) => Self::trash_words(*n),
            Loss::Archive => format!("your ALP-Archive from {}", self.disk),
        }
    }

    /// The disk's name in heavier words: "the *internal disk (512 GB)*".
    fn disk_marked(&self) -> String {
        let disk = self.disk.replace('*', " ");
        match disk.strip_prefix("the ") {
            Some(rest) => format!("the *{rest}*"),
            None => format!("*{disk}*"),
        }
    }

    /// [`Wizard::what`] with what goes and where from between two `*`, for
    /// heavier words.
    pub fn what_marked(&self) -> String {
        let disk = self.disk_marked();
        match &self.loss {
            Loss::Os(_) if self.whole_disk => format!("*everything* on {disk}"),
            Loss::Os(os) => format!("*{}* from {disk}", os.name()),
            Loss::Files => format!("*all files* on {disk}"),
            Loss::OldArchive => format!("*the old ALP-Archive* on {disk}"),
            Loss::OldAlpOs => format!("*the old ALP-OS system and any ALP-Archive* on {disk}"),
            Loss::FromSystem(_) | Loss::Encrypted | Loss::Unknown => {
                format!("*everything* on {disk}")
            }
            Loss::PhotoTrash(n) => format!("*{}*", Self::trash_words(*n)),
            Loss::Archive => format!("*your ALP-Archive* from {disk}"),
        }
    }

    /// The desktop system that goes.
    fn system(&self) -> Option<System> {
        match &self.loss {
            Loss::Os(os) => Some(*os),
            _ => None,
        }
    }

    /// What the popup's papers come out of (`alp:<id>`): a computer with
    /// its system, or the disk.
    pub fn glyph(&self, on: Computer) -> &'static str {
        with_system(self.drive, self.system(), on)
    }

    /// The same for the picture of LAST CHANCE!
    pub fn source(&self, on: Computer) -> Source {
        match self.system() {
            _ if self.is_trash() => Source::Folder,
            Some(os) => Source::System {
                on: if self.drive.outside {
                    Computer::Laptop
                } else {
                    on
                },
                os,
            },
            None => self.drive.source(),
        }
    }

    /// The word on the first popup's red button: an ALP-Archive is
    /// destroyed, anything else deleted.
    pub fn popup_button(&self) -> &'static str {
        match self.loss {
            Loss::OldArchive | Loss::Archive => "delete.destroy",
            _ => "delete.button",
        }
    }

    /// Title and text of the first popup (the text with its heavier words between two `*`).
    pub fn popup(&self) -> (String, String) {
        let disk = self.disk.replace('*', " ");
        match &self.loss {
            Loss::OldAlpOs => (
                "ALP-OS found on this hard disk".into(),
                format!(
                    "You are about to delete *everything on {disk}*: the old ALP-OS system and any ALP-Archive on it, with all its photos and files. This cannot be undone."
                ),
            ),
            Loss::FromSystem(os) => (
                format!("Disk from {os}"),
                format!(
                    "This hard disk comes from *{os}*, and the system itself may be on it. You are about to delete *everything on {disk}*. This cannot be undone."
                ),
            ),
            Loss::Os(os) => {
                let name = match os {
                    System::Other => "operating system".to_string(),
                    _ => format!("{} operating system", os.name()),
                };
                let found = match os {
                    System::Other => "OPERATING SYSTEM".to_string(),
                    _ => os.name().to_uppercase(),
                };
                let why = if self.whole_disk {
                    "from this hard disk"
                } else {
                    "to install ALP-OS here"
                };
                (
                    format!("{found} found on this hard disk"),
                    format!("You are about to delete the *{name}* {why}. This cannot be undone."),
                )
            }
            Loss::OldArchive => (
                "ALP-ARCHIVE found on this hard disk".into(),
                format!(
                    "You are about to delete the old *ALP-Archive* on {}. This cannot be undone.",
                    self.disk_marked()
                ),
            ),
            Loss::Files => (
                "FILES found on this hard disk".into(),
                format!("You are about to delete *all files on {disk}*. This cannot be undone."),
            ),
            Loss::PhotoTrash(n) => (
                "Empty the recycle bin?".into(),
                format!(
                    "You are about to permanently delete *{}*. Without this step they would be removed automatically after 160 days. This cannot be undone.",
                    Self::trash_words(*n)
                ),
            ),
            Loss::Encrypted => (
                "ENCRYPTED DATA found on this hard disk".into(),
                format!(
                    "There may be a Linux system or files on it. ALP-OS cannot look inside. You are about to delete *everything on {disk}*. This cannot be undone."
                ),
            ),
            Loss::Unknown | Loss::Archive => (
                "Delete this hard disk?".into(),
                format!("Everything on *{disk}* will be deleted. This cannot be undone."),
            ),
        }
    }
}

/// Fixed texts of the screens (British English, from demo 0.27).
pub mod text {
    pub const STOP_UNSURE: &str = "If you're unsure what you're doing, it's time to click Cancel.";
    pub const LAST_TITLE: &str = "LAST CHANCE!";
    pub const LAST_WHY: &str = "Why do we ask so many times?";
    pub const LAST_WHY_HELP: &str = "Deleted files often cannot be restored. The ALP-Archive Project recognises how important personal files are, and we do everything we can to prevent deleting them by mistake or by accident.\nDeleting a disk that holds valuable data is a serious event, so we prefer to confirm three times :)";
    pub const TICK_UNDERSTAND: &str =
        "I understand that everything will be deleted and cannot be restored";
    pub const TICK_NOT_BACKUP: &str = "This is not the disk I want to back up";
    pub const TICK_RIGHT_DISK: &str = "I have checked that this is the right disk";
    pub const HOW: &str = "How should it be deleted?";
    pub const NOT_CONNECTED: &str = "Not connected now, so not erased:";
    pub const TICK_TRASH_CHECKED: &str =
        "I have checked the recycle bin and there is nothing in it that I need";
    pub const STOP_TRASH: &str = "Files deleted from the recycle bin can never be brought back.";
    pub const SLIDE: &str = "Slide to confirm";
    pub const LIVE_TITLE: &str = "This computer needs the ALP-OS USB stick to start";
    pub const LIVE_ADVICE: &str = "Keep it safe and leave it plugged in.";
    pub const LIVE_TEXT: &str = "Your ALP-Archive will be on the internal disk.";
    pub const LIVE_HELP: &str = "ALP-OS starts from the USB stick. This computer needs it to start (until you install another operating system.)";
    pub const LIVE_OK: &str = "I understand. Continue";
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn windows() -> Value {
        json!({"do": "delete", "loss": "windows", "confirm": ["popup", "stop", "last_chance"]})
    }

    #[test]
    fn the_warning_names_the_other_disks_of_the_archive() {
        let wd = json!({"name": "sdb", "model": "WD Elements", "size": "4 TB"});
        let bare = json!({"name": "sdc", "model": "", "size": "2 TB"});
        let twin = json!({"name": "sdb", "model": "WD Elements", "size": "4 TB",
            "serial_end": "22A9"});
        let say = |disks: Value, others: Value, sure: bool| {
            archive_line(&json!({"disks": disks, "others": others, "sure": sure}))
        };
        let two = "This disk is part of an ALP-Archive of two disks.";
        let three = "This disk is part of an ALP-Archive of three disks.";
        for (disks, others, sure, line) in [
            (
                json!(2),
                json!([wd]),
                true,
                format!("{two} The other one is WD Elements (4 TB)."),
            ),
            (
                json!(null),
                json!([wd]),
                true,
                format!("{two} The other one is WD Elements (4 TB)."),
            ),
            (
                json!(2),
                json!([twin]),
                true,
                format!("{two} The other one is WD Elements (4 TB, serial number ending in 22A9)."),
            ),
            (
                json!(2),
                json!([]),
                true,
                format!("{two} The other one is not connected."),
            ),
            (
                json!(3),
                json!([wd]),
                true,
                format!("{three} Another one is WD Elements (4 TB)."),
            ),
            (
                json!(3),
                json!([wd, bare]),
                true,
                format!("{three} The others are WD Elements (4 TB) and sdc (2 TB)."),
            ),
            (
                json!(3),
                json!([]),
                true,
                format!("{three} The others are not connected."),
            ),
            (
                json!(null),
                json!([wd]),
                false,
                "This disk may be part of the same ALP-Archive as WD Elements (4 TB).".into(),
            ),
        ] {
            assert_eq!(say(disks, others, sure), Some(line));
        }
        assert_eq!(say(json!(null), json!([]), false), None);
        assert_eq!(archive_line(&Value::Null), None);
    }

    #[test]
    fn every_screen_in_order_then_confirmed() {
        let mut w = Wizard::from_offer(&windows(), "Internal disk (512 GB)").unwrap();
        assert_eq!(w.state(), &State::Showing(Page::Popup));
        w.next();
        assert_eq!(w.state(), &State::Showing(Page::Stop));
        w.next();
        assert_eq!(w.state(), &State::Showing(Page::LastChance));
        // The slide does nothing until both ticks are set.
        w.next();
        assert_eq!(w.state(), &State::Showing(Page::LastChance));
        w.understood = true;
        w.next();
        assert_eq!(w.state(), &State::Showing(Page::LastChance));
        w.not_my_backup = true;
        assert!(w.can_slide());
        w.next();
        assert_eq!(w.state(), &State::Confirmed);
        // Nothing moves after the end.
        w.next();
        w.cancel();
        assert_eq!(w.state(), &State::Confirmed);
    }

    fn choice() -> Choice {
        Choice {
            safe_secs: 18_000,
            encrypted: false,
            many: false,
            missing: String::new(),
        }
    }

    #[test]
    fn destroying_the_archive_needs_a_way_and_both_ticks() {
        let mut w = Wizard::archive_stop("WD Elements (2 TB)");
        assert_eq!(w.state(), &State::Showing(Page::Stop));
        assert_eq!(
            w.what_marked(),
            "*your ALP-Archive* from *WD Elements (2 TB)*"
        );
        w.next();
        assert_eq!(w.state(), &State::Confirmed);

        let mut w = Wizard::archive_last("WD Elements (2 TB)", choice());
        assert_eq!(w.state(), &State::Showing(Page::LastChance));
        assert_eq!(w.way, None, "nothing is chosen for the person");
        assert_eq!(w.tick_two(), text::TICK_RIGHT_DISK);
        w.understood = true;
        w.not_my_backup = true;
        w.next();
        assert_eq!(w.state(), &State::Showing(Page::LastChance));
        w.way = Some(Way::Safe);
        w.understood = false;
        assert!(!w.can_slide());
        w.understood = true;
        w.next();
        assert_eq!(w.state(), &State::Confirmed);
    }

    #[test]
    fn no_other_disk_is_asked_how() {
        // Owner, 2026-12-28 (ADR 0097).
        let w = Wizard::from_offer(&windows(), "x").unwrap();
        assert_eq!(w.choice, None);
        let w = Wizard::for_settings(&["windows".into()], false, "x").unwrap();
        assert_eq!(w.choice, None);
        assert_eq!(Wizard::photo_trash(None).choice, None);
    }

    #[test]
    fn the_pictures_show_what_goes() {
        let mut w = Wizard::from_offer(&windows(), "the internal disk (512 GB)").unwrap();
        w.drive = Drive::new(Kind::Ssd, false);
        assert_eq!(
            w.what_marked(),
            "*Windows* from the *internal disk (512 GB)*"
        );
        assert_eq!(w.glyph(Computer::Laptop), "alp:laptopwin");
        let os = System::Windows;
        let on = Computer::Desktop;
        assert_eq!(w.source(on), Source::System { on, os });
        w.loss = Loss::Files;
        assert_eq!(w.glyph(on), "alp:ssd");
        assert_eq!(w.source(on), Source::Disk(Some("SSD")));
        assert_eq!(Wizard::photo_trash(None).source(on), Source::Folder);
    }

    #[test]
    fn one_question_is_enough_only_without_a_system() {
        let one = |loss: &str| {
            let a = json!({"do": "delete", "loss": loss, "confirm": ["popup"]});
            Wizard::from_offer(&a, "x").map(|mut w| {
                w.next();
                w.state().clone()
            })
        };
        for loss in ["files", "old_archive", "encrypted"] {
            assert_eq!(one(loss), Some(State::Confirmed), "{loss}");
        }
        for loss in ["windows", "macos", "alp_os", "unknown", ""] {
            assert_eq!(one(loss), None, "{loss}");
        }
    }

    #[test]
    fn the_two_ways_say_what_they_do() {
        let (title, time, _) = choice().words(Way::Safe);
        assert_eq!(title, "Safe delete");
        assert_eq!(time, "Can take several hours. This disk: about 5 hours.");
        let quick = |encrypted, many| {
            Choice {
                encrypted,
                many,
                ..choice()
            }
            .words(Way::Quick)
            .2
        };
        assert!(quick(false, false).contains("could still find old photos"));
        assert!(quick(false, true).starts_with("The disks are empty"));
        assert!(quick(true, true).contains("not even with the recovery words"));
    }

    #[test]
    fn times_are_said_in_round_words() {
        for (secs, want) in [
            (0, "about a minute"),
            (60, "about a minute"),
            (61, "about 2 minutes"),
            (89 * 60, "about 89 minutes"),
            (90 * 60, "about 2 hours"),
            (149 * 60, "about 2 hours"),
            (18_000, "about 5 hours"),
        ] {
            assert_eq!(about_time(secs), want, "{secs}");
        }
    }

    #[test]
    fn cancel_anywhere_leaves_the_disk() {
        for steps in 0..3 {
            let mut w = Wizard::from_offer(&windows(), "x").unwrap();
            for _ in 0..steps {
                w.next();
            }
            w.cancel();
            assert_eq!(w.state(), &State::Cancelled, "{steps}");
            w.next();
            assert_eq!(w.state(), &State::Cancelled);
        }
    }

    #[test]
    fn live_screen_comes_first() {
        let a = json!({"do": "delete", "loss": "windows",
            "confirm": ["live_stick_only", "popup", "stop", "last_chance"]});
        let w = Wizard::from_offer(&a, "x").unwrap();
        assert_eq!(w.state(), &State::Showing(Page::LiveStickOnly));
    }

    #[test]
    fn short_or_unknown_lists_are_refused() {
        for c in [
            json!([]),
            json!(["popup", "stop"]),
            json!(["popup", "maybe", "last_chance"]),
            json!("last_chance"),
        ] {
            let a = json!({"do": "delete", "loss": "files", "confirm": c});
            assert!(Wizard::from_offer(&a, "x").is_none(), "{c}");
        }
        assert!(Wizard::from_offer(&json!({"do": "use"}), "x").is_none());
    }

    #[test]
    fn texts_name_what_is_lost() {
        let w = Wizard::from_offer(&windows(), "Internal disk").unwrap();
        assert_eq!(w.what(), "Windows from Internal disk");
        assert_eq!(w.popup().0, "WINDOWS found on this hard disk");
        let d = json!({"do": "destroy", "confirm": ["popup", "stop", "last_chance"]});
        let w = Wizard::from_offer(&d, "Seagate Backup").unwrap();
        assert_eq!(w.loss, Loss::OldArchive);
        assert!(w.popup().0.starts_with("ALP-ARCHIVE"));
        assert_eq!(w.popup_button(), "delete.destroy");
        let f =
            json!({"do": "delete", "loss": "files", "confirm": ["popup", "stop", "last_chance"]});
        let w = Wizard::from_offer(&f, "WD Elements").unwrap();
        assert_eq!(w.what(), "all files on WD Elements");
        assert!(w.popup().1.contains("WD Elements"));
        let e = json!({"do": "delete", "loss": "encrypted", "confirm": ["popup", "stop", "last_chance"]});
        let w = Wizard::from_offer(&e, "Internal disk").unwrap();
        assert_eq!(w.what(), "everything on Internal disk");
        assert_eq!(w.popup().0, "ENCRYPTED DATA found on this hard disk");
        assert!(w.popup().1.contains("*everything on Internal disk*"));
    }

    #[test]
    fn an_old_alp_os_names_the_system_and_its_archive() {
        let del = json!({"do": "delete", "loss": "alp_os",
            "confirm": ["popup", "stop", "last_chance"]});
        let w = Wizard::from_offer(&del, "Old PC disk").unwrap();
        for said in [w.popup().1, w.what()] {
            assert!(said.contains("the old ALP-OS system and any ALP-Archive"));
        }
    }

    #[test]
    fn settings_delete_uses_the_same_three_screens() {
        let w = Wizard::for_settings(&["windows".into()], false, "Internal disk").unwrap();
        assert_eq!(w.what(), "everything on Internal disk");
        assert_eq!(w.state(), &State::Showing(Page::Popup));
        assert_eq!(w.popup().0, "WINDOWS found on this hard disk");
        assert!(w.popup().1.contains("from this hard disk"));
        let mut w = w;
        w.next();
        assert_eq!(w.state(), &State::Showing(Page::Stop));
        w.next();
        assert_eq!(w.state(), &State::Showing(Page::LastChance));
        w.next();
        assert_eq!(w.state(), &State::Showing(Page::LastChance), "ticks first");
        w.understood = true;
        w.not_my_backup = true;
        w.next();
        assert_eq!(w.state(), &State::Confirmed);
        let b = Wizard::for_settings(&["bitlocker".into()], false, "x").unwrap();
        assert_eq!(b.loss, Loss::Os(System::Windows));
        let u = Wizard::for_settings(&["system".into()], false, "x").unwrap();
        assert_eq!(u.loss, Loss::Unknown);
        assert!(Wizard::for_settings(&["alparchive_folder".into()], false, "x").is_none());
        assert!(Wizard::for_settings(&[], false, "x").is_none());
        // Other losses or photos not in the archive: the format page that
        // lists them, not the wizard.
        let mixed = ["windows".to_string(), "alp_pool".to_string()];
        assert!(Wizard::for_settings(&mixed, false, "x").is_none());
        assert!(Wizard::for_settings(&["windows".into()], true, "x").is_none());
    }

    /// Every operating system is named on its first page and asks three
    /// times; one that nobody can name is called that.
    #[test]
    fn any_operating_system_is_named_and_asks_three_times() {
        for (word, title, goes) in [
            ("linux", "LINUX", "*Linux operating system*"),
            ("chrome_os", "CHROMEOS", "*ChromeOS operating system*"),
            ("other_os", "OPERATING SYSTEM", "*operating system*"),
        ] {
            let action = json!({"do": "delete", "loss": word,
                "confirm": ["popup", "stop", "last_chance"]});
            let w = Wizard::from_offer(&action, "PC disk").unwrap();
            let (head, text) = w.popup();
            assert_eq!(head, format!("{title} found on this hard disk"));
            assert!(text.contains(goes), "{text}");
            assert_eq!(w.pages, [Page::Popup, Page::Stop, Page::LastChance]);
        }
    }
}
