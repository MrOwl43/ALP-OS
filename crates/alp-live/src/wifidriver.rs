// SPDX-License-Identifier: AGPL-3.0-or-later
//! Installs and removes the Wi-Fi firmware ALP-OS may not ship (ADR 0042).
//!
//! The computer downloads the vendor's archive itself, checks it against a
//! SHA-256 pinned here, cuts the firmware out with `b43-fwcutter` (free
//! software, in the image) and keeps it on the state partition. The
//! read-only system is never written. The kernel finds the files through
//! `firmware_class.path`; the driver is loaded again so the Wi-Fi starts.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use alp_hw::wifidrivers::{self, FIRMWARE_DIR, Known};

use crate::clock;
use crate::fail::Fail;

/// One download plan: the archive and the file inside it that
/// `b43-fwcutter` reads.
struct Source {
    url: &'static str,
    /// Lower-case hex. Empty: not checked yet, the install refuses.
    sha256: &'static str,
    /// Path inside the archive.
    member: &'static str,
}

/// The b43 plan, as the `firmware-b43-installer` package of Debian and
/// Ubuntu (019-14) fetches it: the same file at the same address, checked
/// 2026-12-24 against that package's pinned SHA-512 (`0144894f...1ae9`).
/// The address is a mirror; the pinned checksum is what makes it safe.
const B43: Source = Source {
    url: "https://github.com/minios-linux/b43-firmware/releases/download/b43-firmware/broadcom-wl-6.30.163.46.tar.bz2",
    sha256: "a07c3b6b277833c7dbe61daa511f908cd66c5e2763eb7a0859abc36cd9335c2d",
    member: "broadcom-wl-6.30.163.46.wl_apsta.o",
};

/// Largest archive accepted (the real one is a few megabytes).
const MAX_BYTES: u64 = 32 * 1024 * 1024;

/// How long a time server gets to answer before the download is tried.
const CLOCK_WAIT: Duration = Duration::from_secs(40);

fn fail(key: &'static str, msg: impl Into<String>) -> Fail {
    Fail::new(key, msg.into())
}

/// Whether ALP-OS can install the driver of `plan` in this version: its
/// download is known and its checksum is pinned. A chip whose driver is
/// not ready is not offered at all (field report 0.3.1: an Install button
/// that could only answer "not ready").
pub fn ready(plan: &str) -> bool {
    source(plan).is_some_and(|s| !s.sha256.is_empty())
}

fn source(plan: &str) -> Option<&'static Source> {
    (plan == "b43").then_some(&B43)
}

/// The known chip with this PCI id that is in this computer.
fn chip(pci_id: &str) -> Result<Known, Fail> {
    wifidrivers::found(Path::new("/sys"), Path::new(FIRMWARE_DIR))
        .into_iter()
        .map(|f| f.chip)
        .find(|k| k.pci_id == pci_id)
        .ok_or_else(|| {
            fail(
                "driver.unknown",
                "ALP-OS has no driver for this device on this computer.",
            )
        })
}

/// A program that failed: its own words go to the log only.
fn broke(cmd: &str, said: &str) {
    eprintln!("alpd: Wi-Fi driver: {cmd}: {}", said.trim());
}

fn run(cmd: &str, args: &[&str]) -> Result<(), Fail> {
    let said = match Command::new(cmd).args(args).output() {
        Ok(o) if o.status.success() => return Ok(()),
        Ok(o) => String::from_utf8_lossy(&o.stderr).into_owned(),
        Err(e) => e.to_string(),
    };
    broke(cmd, &said);
    Err(fail(
        "driver.failed",
        "The driver could not be installed. Please try again.",
    ))
}

/// Fetches `url` into `to`. The clock first: with a wrong one every https
/// server is refused.
fn fetch(url: &str, to: &Path, say: &dyn Fn(&str)) -> Result<(), Fail> {
    if !clock::synced() {
        say("Setting the clock…");
        clock::ready_for_download(CLOCK_WAIT);
    }
    say("Downloading the driver files…");
    let out = Command::new("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--connect-timeout",
            "30",
            "--max-time",
            "300",
            "--max-filesize",
            &MAX_BYTES.to_string(),
            "--output",
        ])
        .arg(to)
        .arg(url)
        .output();
    let (code, said) = match out {
        Ok(o) if o.status.success() => return Ok(()),
        Ok(o) => (
            o.status.code(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        ),
        Err(e) => (None, e.to_string()),
    };
    broke("curl", &said);
    Err(fail(
        "driver.failed",
        clock::download_failed(code, clock::synced()),
    ))
}

/// `sha256sum` of a file, lower-case hex.
fn sha256(path: &Path) -> Result<String, Fail> {
    let out = Command::new("sha256sum").arg(path).output().map_err(|e| {
        fail(
            "driver.failed",
            format!("The download could not be checked: {e}."),
        )
    })?;
    let s = String::from_utf8_lossy(&out.stdout);
    s.split_whitespace()
        .next()
        .filter(|h| h.len() == 64)
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| fail("driver.failed", "The download could not be checked."))
}

/// Tells the kernel where the installed firmware is, now (the kernel
/// command line says the same from the next start).
fn point_kernel(dir: &Path) {
    let _ = fs::write(
        "/sys/module/firmware_class/parameters/path",
        dir.to_string_lossy().as_bytes(),
    );
}

/// Loads the driver again so it asks for its firmware.
fn reload(plan: &str) {
    let _ = Command::new("modprobe").args(["-r", plan]).status();
    let _ = Command::new("modprobe").arg(plan).status();
}

/// Whether a Wi-Fi radio run by the kernel driver `plan` is there.
fn radio(sys: &Path, plan: &str) -> bool {
    fs::read_dir(sys.join("class/ieee80211"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| fs::canonicalize(e.path().join("device/driver")).ok())
        .any(|d| d.file_name().is_some_and(|n| n == plan))
}

/// Waits until the radio is there: the driver reads its firmware in the
/// background after it is loaded.
fn wait_radio(plan: &str) -> bool {
    for _ in 0..40 {
        if radio(Path::new("/sys"), plan) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

/// At start: b43 asks for its firmware when it finds the chip, which can
/// be before the state partition with the firmware is mounted; it does not
/// ask again by itself. A chip whose driver was installed but whose radio
/// is missing gets the driver loaded again, now that the files are there.
pub fn start_installed() {
    for f in wifidrivers::found(Path::new("/sys"), Path::new(FIRMWARE_DIR)) {
        let plan = f.chip.plan;
        if !f.installed || radio(Path::new("/sys"), plan) {
            continue;
        }
        point_kernel(Path::new(FIRMWARE_DIR));
        reload(plan);
        eprintln!(
            "alpd: Wi-Fi driver {plan} loaded again with its installed firmware: {}",
            if wait_radio(plan) {
                "the Wi-Fi is there"
            } else {
                "still no Wi-Fi"
            }
        );
    }
}

/// Download, check, cut out, keep; then reload. `say` gets plain progress
/// lines.
pub fn install(pci_id: &str, say: &dyn Fn(&str)) -> Result<(), Fail> {
    let k = chip(pci_id)?;
    let _one = one();
    let src = source(k.plan).ok_or_else(|| fail("driver.unknown", "No plan for this device."))?;
    if src.sha256.is_empty() {
        return Err(fail(
            "driver.not_ready",
            "This driver is not ready in this version of ALP-OS yet.",
        ));
    }
    let dir = PathBuf::from(FIRMWARE_DIR);
    let work = dir.join(".download");
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).map_err(|e| {
        fail(
            "driver.failed",
            format!("The driver could not be installed: {e}."),
        )
    })?;
    let archive = work.join("archive.tar.bz2");
    let got = fetch(src.url, &archive, say);
    let result = got.and_then(|()| {
        say("Checking the download…");
        if sha256(&archive)? != src.sha256 {
            return Err(fail(
                "driver.checksum",
                "The downloaded file is not the expected one, so nothing was installed.",
            ));
        }
        say("Installing…");
        run(
            "tar",
            &[
                "-x",
                "-j",
                "-f",
                &archive.to_string_lossy(),
                "-C",
                &work.to_string_lossy(),
                "--no-same-owner",
                "--no-same-permissions",
                src.member,
            ],
        )?;
        run(
            "b43-fwcutter",
            &[
                "-w",
                &work.to_string_lossy(),
                &work.join(src.member).to_string_lossy(),
            ],
        )?;
        // In place only when all of it is there.
        let broken = |e: std::io::Error| {
            fail(
                "driver.failed",
                format!("The driver could not be installed: {e}."),
            )
        };
        gone(&wifidrivers::marker(&dir, k.plan)).map_err(broken)?;
        gone(&dir.join(k.plan)).map_err(broken)?;
        fs::rename(work.join(k.plan), dir.join(k.plan)).map_err(broken)?;
        // The files are on the disk before the mark says that they are: after
        // a power cut an empty one counted as installed.
        run("sync", &["-f", &dir.to_string_lossy()])?;
        fs::write(wifidrivers::marker(&dir, k.plan), "").map_err(|e| {
            fail(
                "driver.failed",
                format!("The driver could not be installed: {e}."),
            )
        })
    });
    let _ = fs::remove_dir_all(&work);
    result?;
    point_kernel(&dir);
    reload(k.plan);
    if !wait_radio(k.plan) {
        // Not kept as installed, so it is offered again.
        let _ = fs::remove_file(wifidrivers::marker(&dir, k.plan));
        return Err(fail(
            "driver.failed",
            "The driver files are here, but the Wi-Fi did not start. Try again, or connect a network cable.",
        ));
    }
    eprintln!("alpd: Wi-Fi driver installed for {} ({})", k.name, k.pci_id);
    Ok(())
}

/// One install or removal at a time: they use the same folders.
fn one() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Takes a file or folder away; one that is not there is gone already.
fn gone(at: &Path) -> std::io::Result<()> {
    let r = if at.is_dir() {
        fs::remove_dir_all(at)
    } else {
        fs::remove_file(at)
    };
    match r {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Removes what [`install`] put in place and reloads the driver.
pub fn remove(pci_id: &str) -> Result<(), Fail> {
    let k = chip(pci_id)?;
    let _one = one();
    let dir = PathBuf::from(FIRMWARE_DIR);
    // b43-fwcutter writes into a folder named after the driver.
    // The mark first: without it the rest counts for nothing.
    gone(&wifidrivers::marker(&dir, k.plan))
        .and_then(|()| gone(&dir.join(k.plan)))
        .map_err(|e| {
            eprintln!("alpd: Wi-Fi driver not removed: {e}");
            fail(
                "driver.failed",
                format!("The driver could not be removed: {e}."),
            )
        })?;
    reload(k.plan);
    eprintln!("alpd: Wi-Fi driver removed for {} ({})", k.name, k.pci_id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_known_chip_has_a_plan_over_https() {
        for k in wifidrivers::KNOWN {
            let s = source(k.plan).expect("a plan");
            assert!(s.url.starts_with("https://"), "{}", s.url);
            assert!(s.sha256.is_empty() || s.sha256.len() == 64);
            assert!(!s.member.contains(".."));
        }
    }

    #[test]
    fn a_radio_counts_only_with_its_own_driver() {
        let r = std::env::temp_dir().join(format!("alp-radio-{}", std::process::id()));
        let _ = fs::remove_dir_all(&r);
        assert!(!radio(&r, "b43"));
        let dev = r.join("class/ieee80211/phy0/device");
        fs::create_dir_all(&dev).unwrap();
        assert!(!radio(&r, "b43"), "no driver yet");
        fs::create_dir_all(r.join("bus/bcma/drivers/b43")).unwrap();
        std::os::unix::fs::symlink(r.join("bus/bcma/drivers/b43"), dev.join("driver")).unwrap();
        assert!(radio(&r, "b43"));
        assert!(!radio(&r, "wl"));
        fs::remove_dir_all(&r).unwrap();
    }

    #[test]
    fn unknown_plan_has_no_source() {
        assert!(source("wl").is_none());
    }
}
