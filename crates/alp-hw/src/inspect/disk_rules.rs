// SPDX-License-Identifier: AGPL-3.0-or-later
//! What setup offers for each disk in ALP-OS 0.3 (the owner's disk rules,
//! 2026-12-14 to 2026-12-17, as drawn in clickable demo 0.27).
//!
//! Pure: the caller describes a disk ([`Facts`]) and the setup path
//! ([`Mode`], [`Step`]); [`offer`] says which buttons the disk card shows
//! and which confirmation screens each button needs. Nothing here looks at
//! hardware or touches a disk. `alpd` still refuses to erase the disk ALP-OS
//! runs from, whatever a caller asks (the server guard is separate).
//!
//! The rules, in short:
//! - An empty disk is used as it is: nothing is deleted, no confirmation.
//! - Deleting an operating system goes through three warnings: the popup,
//!   STOP, then LAST CHANCE! (two ticks and the slide). Files, an old
//!   ALP-Archive or what ALP-OS cannot look inside take the popup alone
//!   (demo 0.70). "Ready to set up" names everything that goes.
//! - A full install may delete Windows or macOS on the disk chosen for
//!   ALP-OS and, since the owner's decision of 2026-12-30, on any other disk
//!   chosen for the archive ("erase with a warning").
//! - Windows or macOS on a disk plugged in from outside may be deleted for
//!   the archive, in a full install and in Live, after the same wizard
//!   (owner 2026-12-24).
//! - Live may delete the computer's own disk to keep the ALP-Archive there
//!   (scenario C), with one more screen first: the computer then starts only
//!   with the ALP-OS USB stick.
//! - Portable never deletes: files go into a folder next to what is there.
//! - An old ALP-Archive is offered for restore; destroying it is offered only
//!   in a full install or Live, never in Restore or Portable. The computer's
//!   own disk with one may also become the disk for ALP-OS (owner
//!   2026-12-30); restoring is then offered in the archive step.
//! - An old ALP-OS that does not run now may be deleted like Windows or
//!   macOS; its ALP-Archive goes with it (owner 2026-12-30).
//! - The disk ALP-OS runs from is never offered.

/// How the user chose to use ALP-OS on the "How do you want to use
/// ALP-OS?" page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// ALP-OS is installed on a disk of this computer.
    Full,
    /// "ALP-OS Live Archive": runs from the USB stick, the ALP-Archive is
    /// on a disk.
    LiveArchive,
    /// "ALP-OS Live Portable": runs from the USB stick, devices copy files
    /// into a folder; not an ALP-Archive.
    LivePortable,
    /// Runs from the USB stick and brings back an old ALP-Archive.
    Restore,
}

/// Which disk the current setup page asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Step 1 of a full install: the disk ALP-OS is installed on.
    SystemDisk,
    /// The disk that keeps the ALP-Archive (or the files folder).
    ArchiveDisk,
}

/// Where a disk is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Built into the computer.
    Internal,
    /// Plugged in from outside (USB and similar).
    External,
    /// The USB stick ALP-OS started from.
    StartStick,
}

/// An operating system that setup names on the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopOs {
    Windows,
    MacOs,
    Linux,
    ChromeOs,
    /// BSD and others, or a start-up partition of a system nobody names.
    Other,
}

/// What is on a disk now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    Empty,
    /// Files but no operating system.
    Files,
    /// An operating system other than ALP-OS.
    Os(DesktopOs),
    /// An ALP-OS that does not run now, with any ALP-Archive beside it.
    AlpOs,
    /// An ALP-Archive made earlier (here or on another computer).
    OldArchive,
    /// Encrypted by something else (BitLocker, another system's LUKS):
    /// ALP-OS cannot look inside or keep a folder there.
    Encrypted,
}

/// One disk, as the disk scan saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Facts {
    pub place: Place,
    pub found: Found,
    /// This disk was already chosen for ALP-OS in step 1.
    pub chosen_for_system: bool,
}

/// A confirmation screen of the delete wizard, in the order shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirm {
    /// Live only, the computer's own disk: "This computer will start only
    /// with the ALP-OS USB stick" (scenario C).
    LiveStartsOnlyFromStick,
    /// The first popup ("WINDOWS found ... DELETE" or "Files found").
    Popup,
    /// STOP! with Cancel and Continue, advising a backup first.
    Stop,
    /// LAST CHANCE! with two ticks and the slide (or hold Enter).
    LastChance,
}

/// What the warning screens say is lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loss {
    Os(DesktopOs),
    /// The old ALP-OS and any ALP-Archive on the same disk.
    AlpOs,
    Files,
    OldArchive,
    /// Something ALP-OS cannot look inside (encrypted by another system).
    Encrypted,
}

/// A button on a disk card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// "Use for ALP-OS" / "Use for ALP-Archive": nothing is deleted.
    Use,
    /// "Delete ... and install ALP-OS" / "Delete ... and use".
    Delete { loss: Loss, confirm: Vec<Confirm> },
    /// "Use as a files folder" (Portable): nothing is deleted.
    Folder,
    /// "Restore ALP-Archive": nothing is deleted.
    Restore,
    /// "Destroy ALP-Archive".
    DestroyArchive { confirm: Vec<Confirm> },
}

impl Action {
    /// True for the buttons that delete something.
    pub fn deletes(&self) -> bool {
        matches!(self, Action::Delete { .. } | Action::DestroyArchive { .. })
    }
}

/// Why a disk is listed but cannot be picked on this page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locked {
    /// The USB stick ALP-OS runs from.
    StartStick,
    /// Already chosen for ALP-OS in step 1.
    ChosenForSystem,
    /// Holds Windows or macOS; this page does not delete it.
    HoldsOs(DesktopOs),
    /// Portable cannot keep a folder here (macOS, ALP-OS or encrypted disk); only a
    /// full installation could use it, after deleting everything.
    NeedsFullInstall,
    /// An old ALP-Archive while Portable is chosen: go back and choose
    /// Restore.
    ChooseRestore,
}

/// How the disk card is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Offer {
    /// Not listed on this page at all.
    Hidden,
    /// Listed in the folded "not available" group with the reason.
    Locked(Locked),
    /// Listed with these buttons. `caution` is the red bubble
    /// "CAUTION: Windows is on this disk!".
    Pick {
        actions: Vec<Action>,
        caution: Option<DesktopOs>,
        group: Group,
    },
}

/// The list a disk card goes in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    /// "ALP-Archive found. Restore it?"
    OldArchives,
    /// "Hard disks you can install on" / "Hard disks you can use".
    Disks,
}

/// The [`Facts`] of a disk from the disk scan ([`super::blockdev`]), or
/// `None` for a disk setup cannot use for any reason these rules decide
/// (in use, no medium, write-protected, too small, part of another
/// system's disk group, the running ALP-OS, a start-up disc of another system,
/// a USB disk while the start stick is unknown): those keep their greyed
/// reason from the scan. `chosen_for_system` is filled in by the caller.
///
/// `Found::Empty` comes only from the scan's own "nothing on it"
/// (`Contents::Empty`: no partition table entries and no file system).
pub fn facts(a: &super::blockdev::Assessed, ctx: &super::blockdev::Context) -> Option<Facts> {
    use super::blockdev::{
        Contents, Reason, System, Verdict, encrypted, find_system, reopenable, unfinished_install,
        usable_if_os_deleted,
    };
    let d = &a.disk;
    let place = if d.is_internal() {
        Place::Internal
    } else {
        Place::External
    };
    let named = |s: Option<System>| match s {
        Some(System::Windows) => Some(DesktopOs::Windows),
        Some(System::MacOs) => Some(DesktopOs::MacOs),
        Some(System::Linux) => Some(DesktopOs::Linux),
        Some(System::ChromeOs) => Some(DesktopOs::ChromeOs),
        Some(System::Other | System::Unknown) => Some(DesktopOs::Other),
        Some(System::AlpOs | System::StartMedia) | None => None,
    };
    let found = match &a.verdict {
        Verdict::NotUsable(Reason::BootStick) => {
            return Some(Facts {
                place: Place::StartStick,
                found: Found::Files,
                chosen_for_system: false,
            });
        }
        // Offered for delete only when the installer would then take it.
        Verdict::NotUsable(Reason::HoldsSystem(s)) if usable_if_os_deleted(d, ctx) => match s {
            System::AlpOs => Found::AlpOs,
            _ => Found::Os(named(Some(*s))?),
        },
        Verdict::NotUsable(Reason::HoldsSystem(_)) => return None,
        Verdict::NotUsable(Reason::AlpArchive) => Found::OldArchive,
        Verdict::NotUsable(Reason::Encrypted) if reopenable(d) => Found::OldArchive,
        Verdict::NotUsable(_) => return None,
        Verdict::Usable {
            contents: Contents::Empty,
            ..
        } => Found::Empty,
        Verdict::Usable { .. } => match named(find_system(d)) {
            Some(os) => Found::Os(os),
            None if find_system(d) == Some(System::AlpOs) && !unfinished_install(d) => Found::AlpOs,
            None if encrypted(d) => Found::Encrypted,
            None => Found::Files,
        },
    };
    Some(Facts {
        place,
        found,
        chosen_for_system: false,
    })
}

/// The warning screens before `loss` is agreed to.
fn warnings(loss: Loss, live_internal: bool) -> Vec<Confirm> {
    let mut v = Vec::with_capacity(4);
    if live_internal {
        v.push(Confirm::LiveStartsOnlyFromStick);
    }
    v.push(Confirm::Popup);
    if matches!(loss, Loss::Os(_) | Loss::AlpOs) {
        v.extend([Confirm::Stop, Confirm::LastChance]);
    }
    v
}

fn delete(found: Found, live_internal: bool) -> Action {
    let loss = loss(found);
    Action::Delete {
        loss,
        confirm: warnings(loss, live_internal),
    }
}

fn destroy(live_internal: bool) -> Action {
    Action::DestroyArchive {
        confirm: warnings(Loss::OldArchive, live_internal),
    }
}

/// The red bubble of a disk with a desktop system on it.
fn caution(found: Found) -> Option<DesktopOs> {
    match found {
        Found::Os(os) => Some(os),
        _ => None,
    }
}

fn loss(found: Found) -> Loss {
    match found {
        Found::Os(os) => Loss::Os(os),
        Found::AlpOs => Loss::AlpOs,
        Found::OldArchive => Loss::OldArchive,
        Found::Encrypted => Loss::Encrypted,
        Found::Empty | Found::Files => Loss::Files,
    }
}

fn pick(actions: Vec<Action>, caution: Option<DesktopOs>) -> Offer {
    Offer::Pick {
        actions,
        caution,
        group: Group::Disks,
    }
}

/// The offer for one disk on one setup page.
pub fn offer(mode: Mode, step: Step, d: Facts) -> Offer {
    if d.place == Place::StartStick {
        return Offer::Locked(Locked::StartStick);
    }
    match step {
        Step::SystemDisk => system_disk(mode, d),
        Step::ArchiveDisk => archive_disk(mode, d),
    }
}

fn system_disk(mode: Mode, d: Facts) -> Offer {
    // Only a full install has a system disk step; the Live modes run from
    // the stick.
    if mode != Mode::Full {
        return Offer::Hidden;
    }
    // ALP-OS is installed only on a disk inside the computer: the installer
    // refuses any other (`blockdev::verdict`).
    if d.place != Place::Internal {
        return Offer::Hidden;
    }
    match d.found {
        Found::Empty => pick(vec![Action::Use], None),
        Found::OldArchive => pick(vec![destroy(false)], None),
        found => pick(vec![delete(found, false)], caution(found)),
    }
}

fn archive_disk(mode: Mode, d: Facts) -> Offer {
    if d.chosen_for_system {
        return Offer::Locked(Locked::ChosenForSystem);
    }
    if d.found == Found::OldArchive {
        return match mode {
            Mode::LivePortable => Offer::Locked(Locked::ChooseRestore),
            Mode::Restore => Offer::Pick {
                actions: vec![Action::Restore],
                caution: None,
                group: Group::OldArchives,
            },
            Mode::Full | Mode::LiveArchive => Offer::Pick {
                actions: vec![
                    Action::Restore,
                    // Live: destroying an archive on the computer's own
                    // disk gets the same extra screen as any Live delete
                    // there.
                    destroy(mode == Mode::LiveArchive && d.place == Place::Internal),
                ],
                caution: None,
                group: Group::OldArchives,
            },
        };
    }
    match mode {
        // Restore lists only old archives.
        Mode::Restore => Offer::Hidden,
        Mode::LivePortable => match (d.place, d.found) {
            (Place::External, Found::Os(os @ (DesktopOs::Windows | DesktopOs::MacOs))) => {
                Offer::Locked(Locked::HoldsOs(os))
            }
            (_, Found::Os(DesktopOs::MacOs) | Found::AlpOs | Found::Encrypted) => {
                Offer::Locked(Locked::NeedsFullInstall)
            }
            _ => pick(vec![Action::Folder], None),
        },
        Mode::LiveArchive => match (d.place, d.found) {
            (_, Found::Empty) => pick(vec![Action::Use], None),
            (Place::Internal, found) => pick(vec![delete(found, true)], caution(found)),
            (Place::External | Place::StartStick, found) => with_warning(found),
        },
        Mode::Full => match (d.place, d.found) {
            (_, Found::Empty) => pick(vec![Action::Use], None),
            (_, found) => with_warning(found),
        },
    }
}

/// A disk with something on it, deleted for the archive after its warnings.
/// An operating system too (owner 2026-12-24 and 2026-12-30: never greyed
/// without asking); the red bubble names it.
fn with_warning(found: Found) -> Offer {
    pick(vec![delete(found, false)], caution(found))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Confirm::*;
    use DesktopOs::*;
    use Found::*;
    use Mode::*;
    use Place::*;
    use Step::*;

    fn f(place: Place, found: Found) -> Facts {
        Facts {
            place,
            found,
            chosen_for_system: false,
        }
    }

    fn actions(o: &Offer) -> Vec<Action> {
        match o {
            Offer::Pick { actions, .. } => actions.clone(),
            _ => vec![],
        }
    }

    /// Every (mode, step, place, found) combination: no rule panics, and
    /// the safety promises hold everywhere.
    #[test]
    fn safety_promises_hold_for_every_combination() {
        let modes = [Full, LiveArchive, LivePortable, Restore];
        let steps = [SystemDisk, ArchiveDisk];
        let places = [Internal, External, StartStick];
        let founds = [
            Empty,
            Files,
            Os(Windows),
            Os(MacOs),
            Os(Linux),
            Os(ChromeOs),
            Os(Other),
            AlpOs,
            OldArchive,
            Encrypted,
        ];
        for m in modes {
            for s in steps {
                for p in places {
                    for x in founds {
                        for chosen in [false, true] {
                            let d = Facts {
                                place: p,
                                found: x,
                                chosen_for_system: chosen,
                            };
                            let o = offer(m, s, d);
                            let acts = actions(&o);
                            let ctx = format!("{m:?} {s:?} {d:?} -> {o:?}");
                            // The start stick is never offered.
                            if p == StartStick {
                                assert_eq!(o, Offer::Locked(Locked::StartStick), "{ctx}");
                            }
                            // Portable and Restore never delete.
                            if matches!(m, LivePortable | Restore) {
                                assert!(!acts.iter().any(Action::deletes), "{ctx}");
                            }
                            // An empty disk is never deleted.
                            if x == Empty {
                                assert!(!acts.iter().any(Action::deletes), "{ctx}");
                            }
                            // "Use" prepares the disk without the wizard:
                            // only ever for an empty disk.
                            if acts.contains(&Action::Use) {
                                assert_eq!(x, Empty, "{ctx}");
                            }
                            // A files folder only in Portable, and Restore
                            // only for an old archive.
                            if acts.contains(&Action::Folder) {
                                assert_eq!(m, LivePortable, "{ctx}");
                            }
                            if acts.contains(&Action::Restore) {
                                assert_eq!(x, OldArchive, "{ctx}");
                            }
                            for a in &acts {
                                match a {
                                    Action::Delete { confirm, .. }
                                    | Action::DestroyArchive { confirm } => {
                                        // A system takes all three
                                        // warnings, anything else one.
                                        let system = matches!(x, Os(_) | AlpOs);
                                        let end: &[Confirm] = if system {
                                            &[Popup, Stop, LastChance]
                                        } else {
                                            &[Popup]
                                        };
                                        assert!(confirm.ends_with(end), "{ctx}");
                                        assert_eq!(confirm.contains(&Stop), system, "{ctx}");
                                        // The extra Live screen only for
                                        // Live on the computer's own disk.
                                        let live_int = m == LiveArchive && p == Internal;
                                        assert_eq!(
                                            confirm.contains(&LiveStartsOnlyFromStick),
                                            live_int,
                                            "{ctx}"
                                        );
                                    }
                                    _ => {}
                                }
                            }
                            // Old archives are never deleted without being
                            // offered for restore too; step 1 of a full
                            // install cannot restore, the next step can.
                            if s == ArchiveDisk
                                && acts
                                    .iter()
                                    .any(|a| matches!(a, Action::DestroyArchive { .. }))
                            {
                                assert!(acts.contains(&Action::Restore), "{ctx}");
                            }
                        }
                    }
                }
            }
        }
    }

    /// The demo's disk cards, one row per case (mode, step, disk) ->
    /// expected buttons, from `dlist`/`dActs` in clickable demo 0.27.
    #[test]
    fn demo_027_table() {
        let del = |loss, live| Action::Delete {
            loss,
            confirm: warnings(loss, live),
        };
        let destroy = destroy(false);
        let cases: Vec<(&str, Mode, Step, Facts, Offer)> = vec![
            // Full install, step 1 (L1, L2, D3: Windows laptop/desktop).
            (
                "full sys windows",
                Full,
                SystemDisk,
                f(Internal, Os(Windows)),
                pick(vec![del(Loss::Os(Windows), false)], Some(Windows)),
            ),
            (
                "full sys mac (L4)",
                Full,
                SystemDisk,
                f(Internal, Os(MacOs)),
                pick(vec![del(Loss::Os(MacOs), false)], Some(MacOs)),
            ),
            (
                "full sys empty internal (L3, D4)",
                Full,
                SystemDisk,
                f(Internal, Empty),
                pick(vec![Action::Use], None),
            ),
            (
                "full sys empty external SSD (the installer refuses it)",
                Full,
                SystemDisk,
                f(External, Empty),
                Offer::Hidden,
            ),
            (
                "full sys external with files",
                Full,
                SystemDisk,
                f(External, Files),
                Offer::Hidden,
            ),
            (
                "full sys old archive inside (field report 0.3.65)",
                Full,
                SystemDisk,
                f(Internal, OldArchive),
                pick(vec![destroy.clone()], None),
            ),
            (
                "full sys old archive outside",
                Full,
                SystemDisk,
                f(External, OldArchive),
                Offer::Hidden,
            ),
            (
                "full sys old ALP-OS inside (owner 2026-12-30)",
                Full,
                SystemDisk,
                f(Internal, AlpOs),
                pick(vec![del(Loss::AlpOs, false)], None),
            ),
            (
                "full arch: old ALP-OS on a second disk",
                Full,
                ArchiveDisk,
                f(External, AlpOs),
                pick(vec![del(Loss::AlpOs, false)], None),
            ),
            (
                "live: old ALP-OS inside",
                LiveArchive,
                ArchiveDisk,
                f(Internal, AlpOs),
                pick(vec![del(Loss::AlpOs, true)], None),
            ),
            (
                "portable: old ALP-OS inside",
                LivePortable,
                ArchiveDisk,
                f(Internal, AlpOs),
                Offer::Locked(Locked::NeedsFullInstall),
            ),
            // Full install, step 2.
            (
                "full arch: system disk itself",
                Full,
                ArchiveDisk,
                Facts {
                    place: Internal,
                    found: Empty,
                    chosen_for_system: true,
                },
                Offer::Locked(Locked::ChosenForSystem),
            ),
            (
                "full arch: empty external (L1 hard disk)",
                Full,
                ArchiveDisk,
                f(External, Empty),
                pick(vec![Action::Use], None),
            ),
            (
                "full arch: WD Elements with files (X2)",
                Full,
                ArchiveDisk,
                f(External, Files),
                pick(vec![del(Loss::Files, false)], None),
            ),
            (
                "full arch: old archive (X1)",
                Full,
                ArchiveDisk,
                f(External, OldArchive),
                Offer::Pick {
                    actions: vec![Action::Restore, destroy.clone()],
                    caution: None,
                    group: Group::OldArchives,
                },
            ),
            (
                "full arch: macOS backup disk (X3)",
                Full,
                ArchiveDisk,
                f(External, Os(MacOs)),
                pick(vec![del(Loss::Os(MacOs), false)], Some(MacOs)),
            ),
            (
                "full arch: second internal empty (D2)",
                Full,
                ArchiveDisk,
                f(Internal, Empty),
                pick(vec![Action::Use], None),
            ),
            // Live Archive.
            (
                "live: Windows internal = scenario C",
                LiveArchive,
                ArchiveDisk,
                f(Internal, Os(Windows)),
                pick(vec![del(Loss::Os(Windows), true)], Some(Windows)),
            ),
            (
                "live: empty internal",
                LiveArchive,
                ArchiveDisk,
                f(Internal, Empty),
                pick(vec![Action::Use], None),
            ),
            (
                "live: Windows on external (field report 0.3.3)",
                LiveArchive,
                ArchiveDisk,
                f(External, Os(Windows)),
                pick(vec![del(Loss::Os(Windows), false)], Some(Windows)),
            ),
            (
                "full arch: Windows on a second internal disk",
                Full,
                ArchiveDisk,
                f(Internal, Os(Windows)),
                pick(vec![del(Loss::Os(Windows), false)], Some(Windows)),
            ),
            (
                "live: files on external",
                LiveArchive,
                ArchiveDisk,
                f(External, Files),
                pick(vec![del(Loss::Files, false)], None),
            ),
            (
                "live: old archive",
                LiveArchive,
                ArchiveDisk,
                f(External, OldArchive),
                Offer::Pick {
                    actions: vec![Action::Restore, destroy],
                    caution: None,
                    group: Group::OldArchives,
                },
            ),
            (
                "live: no system step",
                LiveArchive,
                SystemDisk,
                f(Internal, Empty),
                Offer::Hidden,
            ),
            // Live Portable.
            (
                "portable: Windows internal gets a folder",
                LivePortable,
                ArchiveDisk,
                f(Internal, Os(Windows)),
                pick(vec![Action::Folder], None),
            ),
            (
                "portable: macOS internal",
                LivePortable,
                ArchiveDisk,
                f(Internal, Os(MacOs)),
                Offer::Locked(Locked::NeedsFullInstall),
            ),
            (
                "portable: encrypted internal",
                LivePortable,
                ArchiveDisk,
                f(Internal, Encrypted),
                Offer::Locked(Locked::NeedsFullInstall),
            ),
            (
                "portable: files on external",
                LivePortable,
                ArchiveDisk,
                f(External, Files),
                pick(vec![Action::Folder], None),
            ),
            (
                "portable: old archive",
                LivePortable,
                ArchiveDisk,
                f(External, OldArchive),
                Offer::Locked(Locked::ChooseRestore),
            ),
            (
                "portable: macOS backup disk",
                LivePortable,
                ArchiveDisk,
                f(External, Os(MacOs)),
                Offer::Locked(Locked::HoldsOs(MacOs)),
            ),
            // Restore.
            (
                "restore: old archive",
                Restore,
                ArchiveDisk,
                f(External, OldArchive),
                Offer::Pick {
                    actions: vec![Action::Restore],
                    caution: None,
                    group: Group::OldArchives,
                },
            ),
            (
                "restore: other disks hidden",
                Restore,
                ArchiveDisk,
                f(External, Files),
                Offer::Hidden,
            ),
            // The stick, everywhere.
            (
                "stick",
                Full,
                ArchiveDisk,
                f(StartStick, Files),
                Offer::Locked(Locked::StartStick),
            ),
        ];
        for (name, m, s, d, want) in cases {
            assert_eq!(offer(m, s, d), want, "{name}");
        }
    }

    /// Every operating system asks three times, not only Windows and macOS
    /// (review R06): from the disk as lsblk tells it to its warnings.
    #[test]
    fn any_operating_system_has_all_three_warnings() {
        use crate::inspect::blockdev::{Context, Limits, Ours, discover};
        const ROOT: &str = "4f68bce3-e8cd-4db1-96e7-fbcaf984b709";
        const CHROME_ROOT: &str = "3cb8e202-3b7e-47dd-8a3c-7ff2a13cfcec";
        const FILES: &str = "0fc63daf-8483-4772-8e79-3d69d8477de4";
        for (fstype, parttype, found) in [
            ("ext4", ROOT, Os(Linux)),
            ("crypto_LUKS", ROOT, Os(Linux)),
            ("ext2", CHROME_ROOT, Os(ChromeOs)),
            // Only its start-up partition says that there is a system.
            ("ext4", FILES, Os(Other)),
        ] {
            let disk = format!(
                r#"{{"blockdevices":[{{"name":"nvme0n1","type":"disk","size":500107862016,
                "tran":"nvme","model":"PC disk","pttype":"gpt","children":[
                {{"name":"nvme0n1p1","type":"part","size":536870912,"fstype":"vfat",
                 "pttype":"gpt","parttype":"c12a7328-f81f-11d2-ba4b-00a0c93ec93b"}},
                {{"name":"nvme0n1p2","type":"part","size":499000000000,"fstype":"{fstype}",
                 "pttype":"gpt","parttype":"{parttype}"}}]}}]}}"#
            );
            let ctx = Context {
                boot_disk: None,
                sd_cards: &[],
                limits: Limits {
                    system_and_data_bytes: 64_000_000_000,
                    system_bytes: 32_000_000_000,
                    data_bytes: 2_000_000_000,
                },
                delete_os: &[],
                destroy_archive: &[],
                ours: Ours::default(),
            };
            let list = discover(&disk, &ctx).expect("lsblk's own form");
            let d = facts(&list[0], &ctx).expect("a disk setup can use");
            assert_eq!(d.found, found, "{fstype} {parttype}");
            for (mode, step, first) in [
                (Full, SystemDisk, None),
                (Full, ArchiveDisk, None),
                (LiveArchive, ArchiveDisk, Some(LiveStartsOnlyFromStick)),
            ] {
                let want: Vec<_> = first.into_iter().chain([Popup, Stop, LastChance]).collect();
                let Some(Action::Delete { confirm, .. }) = actions(&offer(mode, step, d)).pop()
                else {
                    panic!("{fstype} {parttype}: not offered");
                };
                assert_eq!(confirm, want, "{fstype} {parttype} {mode:?}");
            }
        }
    }
}
