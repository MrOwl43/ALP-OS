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

use alp_hw::wifidrivers::{self, FIRMWARE_DIR, Known};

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

fn run(cmd: &str, args: &[&str]) -> Result<(), Fail> {
    let out = Command::new(cmd).args(args).output().map_err(|e| {
        fail(
            "driver.failed",
            format!("The driver could not be installed: {cmd}: {e}."),
        )
    })?;
    if out.status.success() {
        Ok(())
    } else {
        Err(fail(
            "driver.failed",
            format!(
                "The driver could not be installed: {cmd} said: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        ))
    }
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

/// Download, check, cut out, keep; then reload. `say` gets plain progress
/// lines.
pub fn install(pci_id: &str, say: &dyn Fn(&str)) -> Result<(), Fail> {
    let k = chip(pci_id)?;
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
    say("Downloading the driver files…");
    let max = MAX_BYTES.to_string();
    let got = run(
        "curl",
        &[
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--max-time",
            "300",
            "--max-filesize",
            &max,
            "--output",
            &archive.to_string_lossy(),
            src.url,
        ],
    );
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
                &dir.to_string_lossy(),
                &work.join(src.member).to_string_lossy(),
            ],
        )?;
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
    eprintln!("alpd: Wi-Fi driver installed for {} ({})", k.name, k.pci_id);
    Ok(())
}

/// Removes what [`install`] put in place and reloads the driver.
pub fn remove(pci_id: &str) -> Result<(), Fail> {
    let k = chip(pci_id)?;
    let dir = PathBuf::from(FIRMWARE_DIR);
    // b43-fwcutter writes into a folder named after the driver.
    let _ = fs::remove_dir_all(dir.join(k.plan));
    let _ = fs::remove_file(wifidrivers::marker(&dir, k.plan));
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
    fn unknown_plan_has_no_source() {
        assert!(source("wl").is_none());
    }
}
