// SPDX-License-Identifier: AGPL-3.0-or-later
//! The graphics card for smart search (ADR 0060): what is kept about it,
//! how things stand, and what the scan waits for.
//!
//! - [`boot`] loads the right kernel driver at every start;
//! - [`install`] downloads, checks and removes the files;
//! - here: the facts and the one decision, pure, so they can be tested.
//!
//! alpd (`live_api_gpu.rs`) runs the work and answers the screen.

pub mod boot;
pub mod install;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use alp_hw::gpu::{Card, NVIDIA_DRIVER, Needs};
use serde_json::{Value, json};

/// Everything downloaded for the card, on the state partition: it is no
/// secret, the read-only system stays untouched, and the start needs it
/// before anybody typed a password.
pub const DIR: &str = "/var/lib/alp/gpu";
/// What the last start did ([`boot::Did`]).
pub const BOOT_REPORT: &str = "/run/alp/gpu/boot.json";
/// Read by `alp-screen.service`: how to draw when NVIDIA's driver shows
/// the picture.
pub const SCREEN_ENV: &str = "/run/alp/gpu/screen.env";
/// The list of the driver's files and their SHA-256, in the encrypted
/// index: the files themselves lie on an open partition, so they are
/// compared with this before they are used.
pub const FILE_LIST: &str = "/var/lib/alp-index/alp/gpu/files.sha256";
/// The version of the kernel modules in the image (`image/gpu`).
pub const IMAGE_MODULES: &str = "/usr/lib/alp/gpu/nvidia-modules";

/// Starts with a driver that already showed its picture may end before
/// alpd was up for a while (a power cut) this often in a row.
const STARTS: u32 = 3;

/// What is remembered over restarts (`state.json` in [`DIR`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Kept {
    /// The driver version whose files are in place.
    pub installed: Option<String>,
    /// The card's model file is in place (its SHA-256).
    pub model: Option<String>,
    /// Starts with the driver since the last one that ended well.
    pub starts: u32,
    /// The version somebody signed in with at this computer's screen: its
    /// picture works.
    pub proven: Option<String>,
    /// A screen hung on this card when the driver was installed.
    pub screen: bool,
    /// The driver is set aside, and why (`start`, `modules`, `screen`).
    pub set_aside: Option<String>,
    /// "Not now" was the answer for this card (`vendor:device`).
    pub not_now: Option<String>,
    /// Somebody chose to scan with the processor.
    pub processor: bool,
    /// The last check of the card.
    pub check: Option<Checked>,
}

/// A finished check (`alp-ml card-check`), and what it was made with: a
/// new card, driver or model is checked again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub with: String,
    pub ok: bool,
    /// `no_card`, `wrong`, `slower`, `failed`.
    pub reason: Option<String>,
}

fn word(v: &Value) -> Option<String> {
    v.as_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 200
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".:_- ".contains(&b))
        })
        .map(str::to_string)
}

impl Kept {
    /// A file that cannot be read counts as nothing kept: then no driver is
    /// loaded and the card is offered again.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let v: Value = serde_json::from_str(text).unwrap_or_else(|e| {
            eprintln!("alp-gpu: what was kept about the card cannot be read: {e}");
            Value::Null
        });
        let c = &v["check"];
        Self {
            installed: word(&v["installed"]),
            model: word(&v["model"]),
            starts: v["starts"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0),
            proven: word(&v["proven"]),
            screen: v["screen"].as_bool().unwrap_or(false),
            set_aside: word(&v["set_aside"]),
            not_now: word(&v["not_now"]),
            processor: v["processor"].as_bool().unwrap_or(false),
            check: word(&c["with"]).map(|with| Checked {
                with,
                ok: c["ok"].as_bool().unwrap_or(false),
                reason: word(&c["reason"]),
            }),
        }
    }

    #[must_use]
    pub fn text(&self) -> String {
        json!({
            "installed": self.installed,
            "model": self.model,
            "starts": self.starts,
            "proven": self.proven,
            "screen": self.screen,
            "set_aside": self.set_aside,
            "not_now": self.not_now,
            "processor": self.processor,
            "check": self.check.as_ref().map(|c| json!({
                "with": c.with, "ok": c.ok, "reason": c.reason,
            })),
        })
        .to_string()
    }

    fn file(dir: &Path) -> PathBuf {
        dir.join("state.json")
    }

    #[must_use]
    pub fn load(dir: &Path) -> Self {
        match crate::read_small(&Self::file(dir), 64 << 10) {
            Ok(t) => Self::parse(&t),
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("alp-gpu: what was kept about the card: {e}");
                }
                Self::default()
            }
        }
    }

    /// On the disk when this returns: the start counts on it before it
    /// loads a driver that could stop the computer.
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let to = Self::file(dir);
        // `alp-gpu stop` and alpd may both save while the computer turns off.
        let part = dir.join(format!("state.json.{}.part", std::process::id()));
        let write = || -> std::io::Result<()> {
            fs::create_dir_all(dir)?;
            let mut f = fs::File::create(&part)?;
            f.write_all(self.text().as_bytes())?;
            f.sync_all()?;
            fs::rename(&part, &to)?;
            fs::File::open(dir)?.sync_all()
        };
        write().map_err(|e| format!("{}: {e}", to.display()))
    }
}

/// What is true right now, besides what is kept.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Now {
    /// The download and install runs.
    pub installing: bool,
    /// The card is being tried.
    pub checking: bool,
    /// The kernel driver the card needs has it.
    pub driver_on: bool,
    /// SHA-256 of the model file this computer's rating asks for.
    pub model: String,
    /// The model server gave the card up since the computer started.
    pub gave_up: bool,
}

/// How things stand with the card. The scan follows [`Phase::wait_key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// No card, or none this version can use.
    NoCard,
    NotSupported,
    /// Somebody chose the processor.
    Processor,
    /// The driver (or for AMD the model) can be installed.
    Offer,
    Installing,
    /// Parts are missing that somebody said yes to: a system update brought
    /// other kernel modules, or the download of the model did not finish.
    /// ALP-OS fetches them by itself.
    Refit,
    /// Installed; the next start uses it.
    Restart,
    /// It is, or is about to be, tried.
    Check,
    /// The card looks at the photos.
    Ready,
    /// It works, but the processor is as fast.
    Slower,
    /// The driver did not start, so ALP-OS started without it.
    SetAside,
    /// The card gave no or wrong answers.
    Failed,
}

/// What a check is made with.
#[must_use]
pub fn check_key(card: &Card, model: &str) -> String {
    let driver = match card.needs {
        Needs::NvidiaDriver => NVIDIA_DRIVER,
        _ => "own",
    };
    format!("{} {driver} {model}", card.pci_id)
}

#[must_use]
pub fn phase(card: Option<&Card>, kept: &Kept, now: &Now) -> Phase {
    let Some(card) = card else {
        return Phase::NoCard;
    };
    if card.needs == Needs::NotSupported {
        return Phase::NotSupported;
    }
    if now.installing {
        return Phase::Installing;
    }
    if kept.processor {
        return Phase::Processor;
    }
    if card.needs == Needs::NvidiaDriver {
        match kept.installed.as_deref() {
            None => return Phase::Offer,
            Some(v) if v != NVIDIA_DRIVER => return Phase::Refit,
            Some(_) => {}
        }
        if kept.set_aside.is_some() {
            return Phase::SetAside;
        }
    }
    if kept.model.as_deref() != Some(now.model.as_str()) {
        // Somebody said yes to this card before, only this computer's model
        // changed (a new rating): fetched like after a system update.
        return if card.needs == Needs::NvidiaDriver || kept.model.is_some() {
            Phase::Refit
        } else {
            Phase::Offer
        };
    }
    if card.needs == Needs::NvidiaDriver && !now.driver_on {
        return Phase::Restart;
    }
    if now.checking {
        return Phase::Check;
    }
    match &kept.check {
        Some(c) if c.with == check_key(card, &now.model) => match (c.ok, c.reason.as_deref()) {
            (true, _) if now.gave_up => Phase::Failed,
            (true, _) => Phase::Ready,
            (false, Some("slower")) => Phase::Slower,
            (false, _) => Phase::Failed,
        },
        _ => Phase::Check,
    }
}

impl Phase {
    pub const ALL: [Phase; 12] = [
        Phase::NoCard,
        Phase::NotSupported,
        Phase::Processor,
        Phase::Offer,
        Phase::Installing,
        Phase::Refit,
        Phase::Restart,
        Phase::Check,
        Phase::Ready,
        Phase::Slower,
        Phase::SetAside,
        Phase::Failed,
    ];

    /// Its name for the screen (`gpu.phase` in alpd's state).
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Phase::NoCard => "none",
            Phase::NotSupported => "not_supported",
            Phase::Processor => "processor",
            Phase::Offer => "offer",
            Phase::Installing => "installing",
            Phase::Refit => "refit",
            Phase::Restart => "restart",
            Phase::Check => "check",
            Phase::Ready => "ready",
            Phase::Slower => "slower",
            Phase::SetAside => "set_aside",
            Phase::Failed => "failed",
        }
    }

    /// The scan waits, and this text key says for what. `None`: it goes, on
    /// the card when it is [`Phase::Ready`], else on the processor.
    #[must_use]
    pub fn wait_key(self) -> Option<&'static str> {
        match self {
            Phase::Offer => Some("card3.wait.offer"),
            Phase::Installing => Some("card3.wait.installing"),
            Phase::Refit => Some("card3.wait.refit"),
            Phase::Restart => Some("card3.wait.restart"),
            Phase::Check => Some("card3.wait.check"),
            Phase::SetAside | Phase::Failed => Some("card3.wait.failed"),
            Phase::NoCard
            | Phase::NotSupported
            | Phase::Processor
            | Phase::Ready
            | Phase::Slower => None,
        }
    }
}

/// The note on Home, "A graphics card was found. Install drivers?": while
/// there is something to install and nobody said "Not now" for this card.
#[must_use]
pub fn note(card: Option<&Card>, kept: &Kept, phase: Phase) -> bool {
    phase == Phase::Offer && card.is_some_and(|c| kept.not_now.as_deref() != Some(&c.pci_id))
}

/// Somebody signed in at this computer's own screen, or said that the
/// picture is right (`seen`), or the computer worked for a while or was
/// switched off in the proper way (not `seen`). `loaded` is
/// [`boot::loaded`]: without NVIDIA's driver at this start, nothing is
/// known about it. A new driver needs the first once, because no program
/// can tell whether a screen is dark. The second ends the count of starts:
/// a computer that stops while the card works keeps counting, whoever
/// signed in before. `true`: there is something to save.
pub fn went_well(kept: &mut Kept, loaded: Option<bool>, seen: bool) -> bool {
    let Some(picture) = loaded else { return false };
    let before = kept.clone();
    if seen {
        // Another card's picture says nothing about this driver's.
        if picture {
            kept.proven = kept.installed.clone();
        }
    } else if !picture || (kept.proven.is_some() && kept.proven == kept.installed) {
        kept.starts = 0;
    }
    *kept != before
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn card(needs: Needs) -> Card {
        Card {
            slot: "0000:01:00.0".into(),
            pci_id: "10de:2507".into(),
            name: "NVIDIA GeForce RTX 3050".into(),
            needs,
            first_screen: true,
            driver: None,
        }
    }

    fn installed() -> Kept {
        Kept {
            installed: Some(NVIDIA_DRIVER.into()),
            model: Some("m1".into()),
            ..Kept::default()
        }
    }

    fn on() -> Now {
        Now {
            driver_on: true,
            model: "m1".into(),
            ..Now::default()
        }
    }

    #[test]
    fn kept_reads_back_and_bad_files_are_nothing() {
        let k = Kept {
            installed: Some("580.196.11".into()),
            model: Some("ab12".into()),
            starts: 2,
            proven: Some("580.196.11".into()),
            screen: true,
            set_aside: Some("start".into()),
            not_now: Some("10de:2507".into()),
            processor: true,
            check: Some(Checked {
                with: "10de:2507 580.196.11 ab12".into(),
                ok: false,
                reason: Some("slower".into()),
            }),
        };
        assert_eq!(Kept::parse(&k.text()), k);
        for bad in [
            "",
            "[]",
            "{\"installed\": 5}",
            "{\"installed\": \"../../x\"}",
        ] {
            assert_eq!(Kept::parse(bad), Kept::default(), "{bad}");
        }
    }

    #[test]
    fn kept_is_written_in_one_piece() {
        let d = std::env::temp_dir().join(format!("alp-gpu-kept-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        assert_eq!(Kept::load(&d), Kept::default());
        installed().save(&d).unwrap();
        assert_eq!(Kept::load(&d), installed());
        assert!(!d.join("state.json.part").exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_3050_from_found_to_ready() {
        let c = card(Needs::NvidiaDriver);
        let mut k = Kept::default();
        let mut n = Now {
            model: "m1".into(),
            ..Now::default()
        };
        assert_eq!(phase(Some(&c), &k, &n), Phase::Offer);
        assert!(note(Some(&c), &k, Phase::Offer));
        n.installing = true;
        assert_eq!(phase(Some(&c), &k, &n), Phase::Installing);
        n.installing = false;
        k = installed();
        assert_eq!(phase(Some(&c), &k, &n), Phase::Restart);
        n.driver_on = true;
        assert_eq!(phase(Some(&c), &k, &n), Phase::Check);
        k.check = Some(Checked {
            with: check_key(&c, "m1"),
            ok: true,
            reason: None,
        });
        assert_eq!(phase(Some(&c), &k, &n), Phase::Ready);
        assert_eq!(Phase::Ready.wait_key(), None);
        n.gave_up = true;
        assert_eq!(phase(Some(&c), &k, &n), Phase::Failed);
    }

    #[test]
    fn the_scan_waits_until_the_card_can_be_used_or_somebody_decides() {
        let c = card(Needs::NvidiaDriver);
        let mut k = Kept {
            not_now: Some(c.pci_id.clone()),
            ..Kept::default()
        };
        // "Not now" hides the note; the scan still waits, with its line.
        let p = phase(Some(&c), &k, &Now::default());
        assert!(!note(Some(&c), &k, p));
        assert_eq!(p.wait_key(), Some("card3.wait.offer"));
        k.processor = true;
        assert_eq!(phase(Some(&c), &k, &Now::default()).wait_key(), None);
        // Another card: the note comes back.
        let mut other = c.clone();
        other.pci_id = "10de:1f06".into();
        k.processor = false;
        assert!(note(Some(&other), &k, Phase::Offer));
    }

    #[test]
    fn no_card_or_an_old_one_scans_with_the_processor() {
        let n = Now::default();
        assert_eq!(phase(None, &Kept::default(), &n), Phase::NoCard);
        let old = card(Needs::NotSupported);
        assert_eq!(phase(Some(&old), &Kept::default(), &n), Phase::NotSupported);
        for p in [Phase::NoCard, Phase::NotSupported, Phase::Slower] {
            assert_eq!(p.wait_key(), None);
        }
    }

    #[test]
    fn a_system_update_fetches_the_new_driver_and_a_new_model_too() {
        let c = card(Needs::NvidiaDriver);
        let mut k = installed();
        k.installed = Some("580.100.01".into());
        assert_eq!(phase(Some(&c), &k, &on()), Phase::Refit);
        let k = installed();
        let mut n = on();
        n.model = "m2".into();
        assert_eq!(phase(Some(&c), &k, &n), Phase::Refit);
    }

    #[test]
    fn a_check_counts_only_for_the_same_card_driver_and_model() {
        let c = card(Needs::NvidiaDriver);
        let mut k = installed();
        k.check = Some(Checked {
            with: "10de:1f06 580.196.11 m1".into(),
            ok: true,
            reason: None,
        });
        assert_eq!(phase(Some(&c), &k, &on()), Phase::Check);
        for (reason, want) in [
            ("slower", Phase::Slower),
            ("wrong", Phase::Failed),
            ("no_card", Phase::Failed),
        ] {
            k.check = Some(Checked {
                with: check_key(&c, "m1"),
                ok: false,
                reason: Some(reason.into()),
            });
            assert_eq!(phase(Some(&c), &k, &on()), want, "{reason}");
        }
    }

    #[test]
    fn amd_needs_only_the_model() {
        let c = card(Needs::Nothing);
        let mut k = Kept::default();
        let mut n = on();
        n.driver_on = false;
        assert_eq!(phase(Some(&c), &k, &n), Phase::Offer);
        k.model = Some("m1".into());
        assert_eq!(phase(Some(&c), &k, &n), Phase::Check);
        k.model = Some("m0".into());
        assert_eq!(phase(Some(&c), &k, &n), Phase::Refit);
    }

    #[test]
    fn only_a_person_at_the_screen_proves_the_picture() {
        let mut k = installed();
        k.starts = 1;
        // Installed, not restarted yet: a sign-in says nothing about it.
        assert!(!went_well(&mut k, None, true));
        assert_eq!(k.proven, None);
        // The driver shows the picture and nobody was seen: still open.
        assert!(!went_well(&mut k, Some(true), false));
        assert_eq!(k.starts, 1);
        // Seen; the count ends only with an hour or a proper end.
        assert!(went_well(&mut k, Some(true), true));
        assert_eq!((k.starts, k.proven.as_deref()), (1, Some(NVIDIA_DRIVER)));
        assert!(went_well(&mut k, Some(true), false));
        assert_eq!(k.starts, 0);
        assert!(!went_well(&mut k, Some(true), false));
        // Another card shows the picture: a proper end is enough.
        let mut k = installed();
        k.starts = 1;
        assert!(!went_well(&mut k, Some(false), true));
        assert_eq!(k.proven, None);
        assert!(went_well(&mut k, Some(false), false));
        assert_eq!((k.starts, k.proven.as_deref()), (0, None));
    }

    #[test]
    fn every_phase_has_its_own_word() {
        let mut w: Vec<_> = Phase::ALL.iter().map(|p| p.word()).collect();
        w.sort_unstable();
        w.dedup();
        assert_eq!(w.len(), Phase::ALL.len());
    }
}
