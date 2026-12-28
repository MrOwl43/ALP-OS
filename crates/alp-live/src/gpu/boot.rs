// SPDX-License-Identifier: AGPL-3.0-or-later
//! At every start: which kernel driver gets an NVIDIA card (ADR 0060).
//!
//! udev loads neither `nouveau` nor `nvidia` by itself
//! (`image/gpu/alp-gpu.modprobe.conf`), because whoever has the card first
//! keeps it, and a card `nouveau` has touched may refuse NVIDIA's driver.
//! `alp-gpu-boot.service` runs this once, after the state partition is
//! there and before the screen starts.
//!
//! **The computer always starts with a picture.** `nouveau`, the driver in
//! every ALP-OS, is loaded unless NVIDIA's is installed, goes with this
//! image and did not fail before. Each start with NVIDIA's driver is
//! written down before it is loaded. If the computer stops, hangs or shows
//! nothing, somebody restarts it, and the next start sees that the last one
//! was never confirmed and takes `nouveau`.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use alp_hw::gpu::{self, Card, NVIDIA_DRIVER, Needs};
use serde_json::{Value, json};

use super::{BOOT_REPORT, DIR, IMAGE_MODULES, Kept, SCREEN_ENV, STARTS};

/// How long the driver may take to show a screen device.
const SCREEN_WAIT: Duration = Duration::from_secs(15);

/// Drawn by the processor into plain buffers: NVIDIA's own drawing parts
/// are not installed for the screen, so nothing may look for them.
/// The gallery's web view draws its pages the same way (VERIFY on the card).
///
/// GTK draws with Mesa's software driver, not with cairo: with cairo (GTK
/// 4.18, cage 0.2) every screen off and on left 12 MB in alp-screen and 4 MB
/// in cage at 1920x1080, for good; so it stays level (measured 48 times,
/// ADR 0060). GTK falls back to cairo by itself where that does not start.
const SCREEN_ENV_TEXT: &str = "WLR_RENDERER=pixman\nGSK_RENDERER=gl\n\
     LIBGL_ALWAYS_SOFTWARE=1\nWEBKIT_DISABLE_DMABUF_RENDERER=1\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Load {
    /// No NVIDIA card in this computer.
    Nothing,
    Nouveau,
    Nvidia {
        /// It also shows the picture.
        screen: bool,
    },
}

/// This start is "safe graphics": the kernel was told to keep every graphics
/// driver from the screen. NVIDIA's own driver does not listen to that word.
#[must_use]
pub fn safe_graphics(cmdline: &str) -> bool {
    cmdline.split_whitespace().any(|w| w == "nomodeset")
}

/// What to load, and a new reason to set NVIDIA's driver aside. A `safe`
/// start never takes NVIDIA's driver, and says nothing about it either.
#[must_use]
pub fn decide(
    cards: &[Card],
    kept: &Kept,
    modules: Option<&str>,
    safe: bool,
) -> (Load, Option<&'static str>) {
    if !cards.iter().any(|c| c.pci_id.starts_with("10de:")) {
        return (Load::Nothing, None);
    }
    let Some(card) = gpu::pick(cards).filter(|c| c.needs == Needs::NvidiaDriver) else {
        return (Load::Nouveau, None);
    };
    if safe
        || kept.installed.as_deref() != Some(NVIDIA_DRIVER)
        || modules != Some(NVIDIA_DRIVER)
        || kept.set_aside.is_some()
    {
        return (Load::Nouveau, None);
    }
    let allowed = if kept.proven.as_deref() == Some(NVIDIA_DRIVER) {
        STARTS
    } else {
        1
    };
    if kept.starts >= allowed {
        return (Load::Nouveau, Some("start"));
    }
    (
        Load::Nvidia {
            screen: card.first_screen || kept.screen,
        },
        None,
    )
}

/// The parts of the computer this touches (replaced in unit tests).
pub trait Machine {
    fn modprobe(&self, args: &[&str]) -> Result<(), String>;
    /// The kernel driver that has the card at `slot`.
    fn driver_of(&self, slot: &str) -> Option<String>;
    /// The card has a screen device (`/dev/dri/card*`) within `wait`.
    fn has_screen(&self, slot: &str, wait: Duration) -> bool;
    /// `/dev/nvidiactl`, `/dev/nvidia<n>` and `/dev/nvidia-modeset`, for
    /// the model server's group only.
    fn make_devices(&self, slot: &str) -> Result<(), String>;
}

/// What this start did, for alpd ([`BOOT_REPORT`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Did {
    pub loaded: Load,
    /// Technical words when NVIDIA's driver was tried and did not start.
    pub trouble: Option<String>,
    /// Not even `nouveau` could be loaded, or the screen's card did not get
    /// it: the unit fails and tries it once more.
    pub dark: bool,
}

impl Did {
    fn json(&self) -> Value {
        let (driver, screen) = match self.loaded {
            Load::Nothing => ("none", false),
            Load::Nouveau => ("nouveau", false),
            Load::Nvidia { screen } => ("nvidia", screen),
        };
        json!({"driver": driver, "screen": screen, "trouble": self.trouble})
    }
}

/// NVIDIA's driver was loaded at this start ([`BOOT_REPORT`]), and whether
/// it shows the picture. `None`: it was not.
#[must_use]
pub fn loaded() -> Option<bool> {
    read_report(&fs::read_to_string(BOOT_REPORT).ok()?)
}

fn read_report(text: &str) -> Option<bool> {
    let v: Value = serde_json::from_str(text).ok()?;
    (v["driver"].as_str() == Some("nvidia")).then(|| v["screen"].as_bool() == Some(true))
}

fn load_nvidia(m: &dyn Machine, slot: &str, screen: bool) -> Result<(), (&'static str, String)> {
    m.modprobe(&["nvidia"]).map_err(|e| ("modules", e))?;
    match m.driver_of(slot).as_deref() {
        Some("nvidia") => {}
        d => {
            return Err((
                "modules",
                format!("the card has driver {}", d.unwrap_or("none")),
            ));
        }
    }
    m.make_devices(slot).map_err(|e| ("modules", e))?;
    // Vulkan looks for its device; it touches no screen by itself.
    m.modprobe(&["nvidia-modeset"])
        .map_err(|e| ("modules", e))?;
    if screen {
        m.modprobe(&["nvidia-drm"]).map_err(|e| ("screen", e))?;
        if !m.has_screen(slot, SCREEN_WAIT) {
            return Err(("screen", "no screen device".into()));
        }
    }
    Ok(())
}

/// One start. Never leaves an NVIDIA card without a driver.
pub fn run(cards: &[Card], modules: Option<&str>, safe: bool, dir: &Path, m: &dyn Machine) -> Did {
    let mut kept = Kept::load(dir);
    let (load, aside) = decide(cards, &kept, modules, safe);
    let mut trouble = None;
    if let Some(why) = aside {
        kept.set_aside = Some(why.into());
        kept.starts = 0;
        if let Err(e) = kept.save(dir) {
            trouble = Some(e);
        }
    }
    if let (Load::Nvidia { screen }, Some(card)) = (load, gpu::pick(cards)) {
        kept.starts += 1;
        let r = kept
            .save(dir)
            .map_err(|e| ("start", e))
            .and_then(|()| load_nvidia(m, &card.slot, screen));
        match r {
            Ok(()) => {
                return Did {
                    loaded: load,
                    trouble: None,
                    dark: false,
                };
            }
            Err((why, e)) => {
                let mut all = vec![e];
                for x in ["nvidia-drm", "nvidia-modeset", "nvidia"] {
                    if let Err(e) = m.modprobe(&["-r", x]) {
                        all.push(e);
                    }
                }
                kept.set_aside = Some(why.into());
                kept.starts = 0;
                if let Err(e) = kept.save(dir) {
                    all.push(e);
                }
                trouble = Some(all.join("; "));
            }
        }
    }
    let mut dark = false;
    let mut said = |e: String| {
        let before = trouble.take().map_or_else(String::new, |t| t + "; ");
        trouble = Some(format!("{before}nouveau: {e}"));
    };
    if load != Load::Nothing {
        if let Err(e) = m.modprobe(&["nouveau"]) {
            dark = true;
            said(e);
        } else if let Some(card) = gpu::pick(cards)
            && m.driver_of(&card.slot).as_deref() == Some("nvidia")
        {
            // Loading a module says nothing about the card: NVIDIA's driver
            // could not be taken off it, so nouveau did not get it.
            dark = card.first_screen;
            said("NVIDIA's driver still has the card".into());
        }
    }
    Did {
        loaded: if load == Load::Nothing || dark {
            Load::Nothing
        } else {
            Load::Nouveau
        },
        trouble,
        dark,
    }
}

/// This computer.
struct Real;

fn command(cmd: &str, args: &[&str]) -> Result<(), String> {
    let o = Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| format!("{cmd}: {e}"))?;
    if o.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{cmd} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&o.stderr).trim()
        ))
    }
}

/// "Device Minor: \t 0" in `/proc/driver/nvidia/gpus/<slot>/information`.
fn minor(information: &str) -> Option<u32> {
    information
        .lines()
        .find_map(|l| l.strip_prefix("Device Minor:"))
        .and_then(|n| n.trim().parse().ok())
}

/// Is it the character device with these numbers?
fn is_device(m: &fs::Metadata, major: u64, minor: u32) -> bool {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    // As the C library packs them (makedev(3)), for numbers below 4096/256.
    m.file_type().is_char_device() && m.rdev() == (major << 8 | u64::from(minor))
}

/// Whole or not at all, for who reads it meanwhile.
fn publish(at: &Path, text: &str) -> Result<(), String> {
    let new = at.with_extension("new");
    fs::write(&new, text)
        .and_then(|()| fs::rename(&new, at))
        .map_err(|e| e.to_string())
}

impl Machine for Real {
    fn modprobe(&self, args: &[&str]) -> Result<(), String> {
        command("modprobe", args)
    }

    fn driver_of(&self, slot: &str) -> Option<String> {
        gpu::cards(Path::new("/sys"))
            .into_iter()
            .find(|c| c.slot == slot)?
            .driver
    }

    fn has_screen(&self, slot: &str, wait: Duration) -> bool {
        let dir = Path::new("/sys/bus/pci/devices").join(slot).join("drm");
        let step = Duration::from_millis(250);
        let mut left = wait;
        loop {
            let found = fs::read_dir(&dir).into_iter().flatten().flatten().any(|e| {
                let n = e.file_name();
                let n = n.to_string_lossy();
                n.starts_with("card") && Path::new("/dev/dri").join(&*n).exists()
            });
            if found || left.is_zero() {
                return found;
            }
            std::thread::sleep(step);
            left = left.saturating_sub(step);
        }
    }

    fn make_devices(&self, slot: &str) -> Result<(), String> {
        let info = Path::new("/proc/driver/nvidia/gpus")
            .join(slot)
            .join("information");
        let text = fs::read_to_string(&info).map_err(|e| format!("{}: {e}", info.display()))?;
        let n = minor(&text).ok_or("the driver gives the card no number")?;
        // Major 195 and the last two numbers: NVIDIA's README, "device
        // files". The driver is told not to make them (NVreg_
        // ModifyDeviceFiles=0), so nobody else gets at the card.
        for (name, number) in [
            (format!("/dev/nvidia{n}"), n),
            ("/dev/nvidiactl".to_string(), 255),
            ("/dev/nvidia-modeset".to_string(), 254),
        ] {
            // One that is not this very device goes first.
            let stale = match fs::symlink_metadata(&name) {
                Ok(m) => !is_device(&m, 195, number),
                Err(_) => false,
            };
            if stale {
                fs::remove_file(&name).map_err(|e| format!("{name}: {e}"))?;
            }
            if fs::symlink_metadata(&name).is_err() {
                command(
                    "mknod",
                    &["-m", "0660", &name, "c", "195", &number.to_string()],
                )?;
            }
            command("chown", &["root:alp-ml", &name])?;
            command("chmod", &["0660", &name])?;
        }
        Ok(())
    }
}

/// `alp-gpu boot`.
pub fn main() -> i32 {
    let cards = gpu::cards(Path::new("/sys"));
    let modules = fs::read_to_string(IMAGE_MODULES).ok();
    let did = run(
        &cards,
        modules.as_deref().map(str::trim),
        safe_graphics(&fs::read_to_string("/proc/cmdline").unwrap_or_default()),
        Path::new(DIR),
        &Real,
    );
    let report = Path::new(BOOT_REPORT);
    // Said only: the driver is loaded, and a failed service would load the
    // other one on top of it.
    let said = |what: &str, r: Result<(), String>| {
        if let Err(e) = r {
            eprintln!("alp-gpu: {what}: {e}");
        }
    };
    if let Some(d) = report.parent() {
        said(
            "the folder of the report",
            fs::create_dir_all(d).map_err(|e| e.to_string()),
        );
    }
    said("the report", publish(report, &did.json().to_string()));
    // Only when the start screen itself came from the card: then it is the
    // one the screen program draws on.
    let first = gpu::pick(&cards).is_some_and(|c| c.first_screen);
    if did.loaded == (Load::Nvidia { screen: true }) && first {
        said(
            "the screen's settings",
            publish(Path::new(SCREEN_ENV), SCREEN_ENV_TEXT),
        );
    } else {
        said(
            "the screen's old settings",
            match fs::remove_file(SCREEN_ENV) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            },
        );
    }
    println!("alp-gpu: {}", did.json());
    i32::from(did.dark)
}

/// `alp-gpu stop`: the computer is switched off or restarts in the proper
/// way, so this start did not hang.
pub fn stop() -> i32 {
    let dir = Path::new(DIR);
    let mut kept = Kept::load(dir);
    if super::went_well(&mut kept, loaded(), false)
        && let Err(e) = kept.save(dir)
    {
        eprintln!("alp-gpu: {e}");
        return 1;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::tests::card;
    use std::cell::RefCell;
    use std::path::PathBuf;

    /// With cairo each screen off and on takes memory for good (R14).
    #[test]
    fn the_screen_without_a_card_is_not_drawn_with_cairo() {
        let words: Vec<_> = SCREEN_ENV_TEXT.lines().collect();
        assert_eq!(
            words,
            [
                "WLR_RENDERER=pixman",
                "GSK_RENDERER=gl",
                "LIBGL_ALWAYS_SOFTWARE=1",
                "WEBKIT_DISABLE_DMABUF_RENDERER=1"
            ]
        );
    }

    #[test]
    fn the_report_says_whether_nvidias_driver_is_there() {
        for (loaded, want) in [
            (Load::Nothing, None),
            (Load::Nouveau, None),
            (Load::Nvidia { screen: false }, Some(false)),
            (Load::Nvidia { screen: true }, Some(true)),
        ] {
            let d = Did {
                loaded,
                trouble: None,
                dark: false,
            };
            assert_eq!(read_report(&d.json().to_string()), want);
        }
    }

    #[derive(Default)]
    struct Pretend {
        log: RefCell<Vec<String>>,
        fails: Vec<&'static str>,
        no_screen: bool,
        /// `starts` in the kept file when `nvidia` was loaded.
        dir: PathBuf,
        starts_at_load: RefCell<Option<u32>>,
    }

    impl Machine for Pretend {
        fn modprobe(&self, args: &[&str]) -> Result<(), String> {
            let line = args.join(" ");
            if line == "nvidia" {
                *self.starts_at_load.borrow_mut() = Some(Kept::load(&self.dir).starts);
            }
            self.log.borrow_mut().push(line.clone());
            if self.fails.contains(&line.as_str()) {
                Err(format!("{line} failed"))
            } else {
                Ok(())
            }
        }
        fn driver_of(&self, _: &str) -> Option<String> {
            let log = self.log.borrow();
            let took = |l: &str| log.iter().any(|x| x == l) && !self.fails.contains(&l);
            Some(
                if took("nvidia") && !took("-r nvidia") {
                    "nvidia"
                } else {
                    "nouveau"
                }
                .into(),
            )
        }
        fn has_screen(&self, _: &str, _: Duration) -> bool {
            !self.no_screen
        }
        fn make_devices(&self, _: &str) -> Result<(), String> {
            self.log.borrow_mut().push("devices".into());
            Ok(())
        }
    }

    fn at(tag: &str, kept: &Kept) -> PathBuf {
        let d = std::env::temp_dir().join(format!("alp-gpu-boot-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        kept.save(&d).unwrap();
        d
    }

    fn pretend(dir: &Path) -> Pretend {
        Pretend {
            dir: dir.to_path_buf(),
            ..Pretend::default()
        }
    }

    fn good() -> Kept {
        Kept {
            installed: Some(NVIDIA_DRIVER.into()),
            ..Kept::default()
        }
    }

    const V: Option<&str> = Some(NVIDIA_DRIVER);

    #[test]
    fn without_the_driver_every_nvidia_card_gets_nouveau() {
        let c = [card(Needs::NvidiaDriver)];
        assert_eq!(
            decide(&c, &Kept::default(), V, false),
            (Load::Nouveau, None)
        );
        // Too old for NVIDIA's driver.
        let old = [card(Needs::NotSupported)];
        assert_eq!(decide(&old, &good(), V, false), (Load::Nouveau, None));
        // The image has other modules (after a system update), or none.
        assert_eq!(
            decide(&c, &good(), Some("595.1"), false),
            (Load::Nouveau, None)
        );
        assert_eq!(decide(&c, &good(), None, false), (Load::Nouveau, None));
    }

    #[test]
    fn a_computer_without_nvidia_loads_nothing() {
        let mut amd = card(Needs::Nothing);
        amd.pci_id = "1002:73df".into();
        assert_eq!(decide(&[amd], &good(), V, false), (Load::Nothing, None));
        assert_eq!(decide(&[], &good(), V, false), (Load::Nothing, None));
    }

    #[test]
    fn a_start_nobody_confirmed_sets_the_driver_aside() {
        let c = [card(Needs::NvidiaDriver)];
        let mut k = good();
        assert_eq!(decide(&c, &k, V, false).0, Load::Nvidia { screen: true });
        k.starts = 1;
        assert_eq!(decide(&c, &k, V, false), (Load::Nouveau, Some("start")));
        // Once somebody saw its picture, a power cut or two is forgiven.
        k.proven = Some(NVIDIA_DRIVER.into());
        assert_eq!(decide(&c, &k, V, false).0, Load::Nvidia { screen: true });
        k.starts = STARTS;
        assert_eq!(decide(&c, &k, V, false), (Load::Nouveau, Some("start")));
    }

    /// "Safe graphics" is what somebody picks when the picture is gone: it
    /// must not load the driver that took it away, nor use up its tries.
    #[test]
    fn safe_graphics_leaves_nvidias_driver_out() {
        assert!(safe_graphics("quiet nomodeset loglevel=7"));
        assert!(!safe_graphics("quiet x.nomodeset=1 loglevel=7"));
        let mut k = good();
        k.proven = Some(NVIDIA_DRIVER.into());
        k.starts = STARTS;
        let d = at("safe", &k);
        let m = pretend(&d);
        let did = run(&[card(Needs::NvidiaDriver)], V, true, &d, &m);
        assert_eq!((did.loaded, did.trouble), (Load::Nouveau, None));
        assert_eq!(*m.log.borrow(), ["nouveau"]);
        assert_eq!(Kept::load(&d), k, "nothing is counted or set aside");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_second_card_without_a_screen_leaves_the_picture_alone() {
        let mut c = card(Needs::NvidiaDriver);
        c.first_screen = false;
        let d = at("second", &good());
        let m = pretend(&d);
        let did = run(&[c.clone()], V, false, &d, &m);
        assert_eq!(did.loaded, Load::Nvidia { screen: false });
        assert_eq!(*m.log.borrow(), ["nvidia", "devices", "nvidia-modeset"]);
        // A screen hung on it when the driver was installed.
        let mut k = good();
        k.screen = true;
        assert_eq!(decide(&[c], &k, V, false).0, Load::Nvidia { screen: true });
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_start_is_written_down_before_the_driver_loads() {
        let d = at("written", &good());
        let m = pretend(&d);
        run(&[card(Needs::NvidiaDriver)], V, false, &d, &m);
        assert_eq!(*m.starts_at_load.borrow(), Some(1));
        // The computer stopped there: the next start takes nouveau, and so
        // do all after it until somebody tries again.
        for _ in 0..2 {
            let m = pretend(&d);
            let did = run(&[card(Needs::NvidiaDriver)], V, false, &d, &m);
            assert_eq!(did.loaded, Load::Nouveau);
            assert_eq!(*m.log.borrow(), ["nouveau"]);
        }
        assert_eq!(Kept::load(&d).set_aside.as_deref(), Some("start"));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn every_failure_ends_with_nouveau() {
        for (tag, fails, no_screen, why) in [
            ("f1", vec!["nvidia"], false, "modules"),
            ("f2", vec!["nvidia-modeset"], false, "modules"),
            ("f3", vec!["nvidia-drm"], false, "screen"),
            ("f4", vec![], true, "screen"),
        ] {
            let d = at(tag, &good());
            let m = Pretend {
                fails,
                no_screen,
                ..pretend(&d)
            };
            let did = run(&[card(Needs::NvidiaDriver)], V, false, &d, &m);
            assert_eq!(did.loaded, Load::Nouveau, "{tag}");
            assert!(did.trouble.is_some());
            assert_eq!(m.log.borrow().last().unwrap(), "nouveau", "{tag}");
            assert!(m.log.borrow().contains(&"-r nvidia".to_string()));
            assert_eq!(Kept::load(&d).set_aside.as_deref(), Some(why), "{tag}");
            fs::remove_dir_all(&d).unwrap();
        }
    }

    #[test]
    fn a_card_that_nvidias_driver_keeps_is_not_told_as_nouveau() {
        let d = at("stuck", &good());
        let m = Pretend {
            fails: vec!["nvidia-drm", "-r nvidia"],
            ..pretend(&d)
        };
        let did = run(&[card(Needs::NvidiaDriver)], V, false, &d, &m);
        assert_eq!((did.loaded, did.dark), (Load::Nothing, true));
        assert!(did.trouble.unwrap().contains("-r nvidia failed"));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_state_that_cannot_be_written_never_risks_the_driver() {
        // The folder is a file: nothing can be saved in it.
        let d = at("ro", &good());
        let k = d.join("state.json");
        let text = fs::read(&k).unwrap();
        fs::remove_dir_all(&d).unwrap();
        fs::create_dir_all(d.join(format!("state.json.{}.part", std::process::id()))).unwrap();
        fs::write(&k, text).unwrap();
        let m = pretend(&d);
        let did = run(&[card(Needs::NvidiaDriver)], V, false, &d, &m);
        assert_eq!(did.loaded, Load::Nouveau);
        assert!(!m.log.borrow().iter().any(|l| l == "nvidia"));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn reads_the_drivers_own_number() {
        let t = "Model: \t\t NVIDIA GeForce RTX 3050\nIRQ:   \t\t 140\nDevice Minor: \t 0\nGPU Excluded:\t No\n";
        assert_eq!(minor(t), Some(0));
        assert_eq!(minor("Model: x\n"), None);
    }
}
