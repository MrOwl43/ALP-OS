// SPDX-License-Identifier: AGPL-3.0-or-later
//! Downloads, checks, unpacks and removes what a graphics card needs
//! (ADR 0060, after the pattern of ADR 0042):
//!
//! - for NVIDIA, the closed parts of its driver (Vulkan libraries and the
//!   card's own firmware), from NVIDIA's address. The kernel modules are
//!   open source and part of the image;
//! - for every card, the search model with half-precision numbers.
//!
//! Each download is compared with a SHA-256 pinned in this program before
//! anything reads it. NVIDIA's package is a shell script: it runs without
//! network, without rights and sees only its own folder. What comes out is
//! taken by name, listed with its SHA-256, and compared with that list at
//! every use ([`check_files`]).

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use alp_hw::gpu::{Card, NVIDIA_DRIVER, Needs};
use alp_hw::wifidrivers::FIRMWARE_DIR;
use bitcoin_hashes::{Hash, HashEngine, sha256};

use super::{DIR, Kept};
use crate::fail::Fail;

/// A pinned download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub url: String,
    /// Exact, or `None` when only the largest size is known.
    pub size: Option<u64>,
    /// Never more than this is written.
    pub max: u64,
    /// Lower-case hex.
    pub sha256: String,
}

/// The card's search model, and where it goes (`<models>/<dir>/<file>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub source: Source,
    pub dir: String,
    pub file: String,
}

/// NVIDIA's package for Linux without the 32-bit parts. SHA-256 from
/// NVIDIA's own `.sha256sum` beside it, read 2026-12-22. The same values
/// are in `image/gpu/driver.lock`.
#[must_use]
pub fn nvidia_package() -> Source {
    Source {
        url: format!(
            "https://download.nvidia.com/XFree86/Linux-x86_64/{NVIDIA_DRIVER}/NVIDIA-Linux-x86_64-{NVIDIA_DRIVER}-no-compat32.run"
        ),
        size: None,
        max: 400 << 20,
        sha256: "cb77267538bfc7823ff14fb1a7834a91e541d8568c93b2ab7ead63f8f7ddea5d".into(),
    }
}

/// The size of NVIDIA's package as their pages say it, for "about 0.5 GB".
pub const DRIVER_ABOUT: u64 = 312_000_000;

/// Free room needed while NVIDIA's package is unpacked: the package (about
/// 312 MB), all it holds (about 1.1 GB, VERIFY on the first real install)
/// and what stays.
const DRIVER_ROOM: u64 = 1_600_000_000;
/// Kept free beside the model.
const SPARE_ROOM: u64 = 100_000_000;

/// Libraries that must come out, or the driver cannot work.
const MUST: [&str; 4] = [
    "libEGL_nvidia",
    "libnvidia-eglcore",
    "libnvidia-glsi",
    "libnvidia-tls",
];

/// Parts that only games, video, CUDA, OpenCL or X need. Everything else
/// that is NVIDIA's own is kept, because which library asks for which
/// changes between versions.
const NOT_NEEDED: [&str; 18] = [
    "libnvidia-cfg",
    "libnvidia-container",
    "libnvidia-egl-wayland",
    "libnvidia-egl-wayland2",
    "libnvidia-egl-xcb",
    "libnvidia-egl-xlib",
    "libnvidia-encode",
    "libnvidia-fbc",
    "libnvidia-gtk2",
    "libnvidia-gtk3",
    "libnvidia-ngx",
    "libnvidia-nvvm",
    "libnvidia-opencl",
    "libnvidia-opticalflow",
    "libnvidia-ptxjitcompiler",
    "libnvidia-sandboxutils",
    "libnvidia-vksc-core",
    "libnvidia-wayland-client",
];

/// What is going on, for the screen and the live panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Bytes of NVIDIA's package so far, and of how many when known.
    Driver(u64, Option<u64>),
    Unpack,
    Model(u64, Option<u64>),
    Finish,
}

fn fail(key: &'static str, msg: impl Into<String>) -> Fail {
    Fail::new(key, msg.into())
}

fn io(e: impl std::fmt::Display) -> Fail {
    fail(
        "card.failed",
        format!("The driver could not be installed: {e}."),
    )
}

/// Where things go (replaced in unit tests).
#[derive(Debug, Clone)]
pub struct Places {
    pub dir: PathBuf,
    pub firmware: PathBuf,
}

impl Default for Places {
    fn default() -> Self {
        Self {
            dir: DIR.into(),
            firmware: FIRMWARE_DIR.into(),
        }
    }
}

impl Places {
    fn work(&self) -> PathBuf {
        self.dir.join(".work")
    }

    #[must_use]
    pub fn driver(&self) -> PathBuf {
        self.dir.join("nvidia")
    }

    #[must_use]
    pub fn models(&self) -> PathBuf {
        self.dir.join("models")
    }

    fn cards_firmware(&self) -> PathBuf {
        self.firmware.join("nvidia").join(NVIDIA_DRIVER)
    }
}

/// SHA-256 of a file, read in pieces: a model is hundreds of MB.
pub fn sha256_of(path: &Path) -> std::io::Result<String> {
    let mut f = fs::File::open(path)?;
    let mut e = sha256::Hash::engine();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok(sha256::Hash::from_engine(e).to_string());
        }
        e.input(&buf[..n]);
    }
}

fn is_right(path: &Path, s: &Source) -> bool {
    fs::metadata(path).is_ok_and(|m| s.size.is_none_or(|n| n == m.len()))
        && sha256_of(path).is_ok_and(|h| h == s.sha256)
}

/// Downloads `s` to `to`. A line that breaks goes on where it stopped; a
/// wrong file is never kept.
fn download(s: &Source, to: &Path, seen: &mut dyn FnMut(u64)) -> Result<(), Fail> {
    if is_right(to, s) {
        return Ok(());
    }
    let part = to.with_extension("part");
    if fs::metadata(&part).is_ok_and(|m| m.len() > s.max) {
        fs::remove_file(&part).map_err(io)?;
    }
    // A clock that is behind refuses every https server.
    crate::clock::ready_for_download(Duration::from_secs(40));
    let mut child = Command::new("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--connect-timeout",
            "30",
            // A line slower than 1 KB a second for two minutes is dead.
            "--speed-limit",
            "1000",
            "--speed-time",
            "120",
            "--retry",
            "5",
            "--retry-delay",
            "10",
            "--retry-all-errors",
            "--continue-at",
            "-",
            "--max-filesize",
            &s.max.to_string(),
            "--output",
        ])
        .arg(&part)
        .arg(&s.url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(io)?;
    let done = loop {
        let have = fs::metadata(&part).map_or(0, |m| m.len());
        seen(have);
        // `--max-filesize` knows only what the server says beforehand.
        if have > s.max {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(&part);
            return Err(wrong_file());
        }
        match child.try_wait().map_err(io)? {
            Some(st) => break st,
            None => std::thread::sleep(Duration::from_millis(500)),
        }
    };
    if !done.success() {
        let mut why = String::new();
        if let Some(mut e) = child.stderr.take() {
            let _ = e.read_to_string(&mut why);
        }
        eprintln!("alpd: graphics card download: {}", why.trim());
        // 33 and 416: the server cannot go on in the middle; from the
        // start next time.
        if done.code() == Some(33) || why.contains("416") {
            let _ = fs::remove_file(&part);
        }
        return Err(fail(
            "card.download",
            "The download did not finish. Check the internet connection and try again; it goes on where it stopped.",
        ));
    }
    if !is_right(&part, s) {
        let _ = fs::remove_file(&part);
        return Err(wrong_file());
    }
    fs::rename(&part, to).map_err(io)
}

fn wrong_file() -> Fail {
    fail(
        "card.checksum",
        "The downloaded file is not the expected one, so nothing was installed.",
    )
}

/// The `systemd-run` arguments that unpack NVIDIA's package in `work`.
fn unpack_args(work: &Path) -> Vec<String> {
    let mut a: Vec<String> = ["--quiet", "--wait", "--collect", "--pipe"]
        .map(String::from)
        .into();
    for p in [
        // Root without any of root's rights: it can write the folder that
        // belongs to root and nothing else.
        "CapabilityBoundingSet=",
        "NoNewPrivileges=yes",
        "PrivateNetwork=yes",
        // Empty = no sockets ("none" is refused by systemd-run).
        "RestrictAddressFamilies=",
        "PrivateDevices=yes",
        "PrivateTmp=yes",
        "PrivateIPC=yes",
        "ProtectSystem=strict",
        "ProtectHome=yes",
        "ProtectProc=invisible",
        "ProtectKernelTunables=yes",
        "ProtectKernelModules=yes",
        "ProtectKernelLogs=yes",
        "ProtectControlGroups=yes",
        "ProtectClock=yes",
        "RestrictNamespaces=yes",
        "RestrictSUIDSGID=yes",
        "LockPersonality=yes",
        "SystemCallArchitectures=native",
        "SystemCallFilter=@system-service",
        "TemporaryFileSystem=/var/lib:ro /run/alp:ro",
        "InaccessiblePaths=-/var/log -/etc/shadow -/etc/gshadow -/run/credentials -/srv -/mnt -/media",
        "MemoryMax=2G",
        "TasksMax=64",
        "LimitCORE=0",
        "UMask=0022",
        "RuntimeMaxSec=900",
        "WorkingDirectory=/unpack",
    ] {
        a.extend(["-p".into(), p.into()]);
    }
    a.extend(["-p".into(), format!("BindPaths={}:/unpack", work.display())]);
    a.extend(
        [
            "sh",
            "/unpack/driver.run",
            "--extract-only",
            "--target",
            "/unpack/out",
        ]
        .map(String::from),
    );
    a
}

fn unpack(work: &Path) -> Result<PathBuf, Fail> {
    let out = work.join("out");
    let _ = fs::remove_dir_all(&out);
    let o = Command::new("systemd-run")
        .args(unpack_args(work))
        .stdin(Stdio::null())
        .output()
        .map_err(io)?;
    if !o.status.success() {
        eprintln!(
            "alpd: NVIDIA's package did not unpack: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        );
        return Err(fail(
            "card.failed",
            "The driver could not be unpacked, so nothing was installed.",
        ));
    }
    Ok(out)
}

/// `libnvidia-eglcore.so.580.196.11` -> `libnvidia-eglcore`, for NVIDIA's
/// own libraries of this version only.
fn library(name: &str) -> Option<&str> {
    let base = name.strip_suffix(NVIDIA_DRIVER)?.strip_suffix(".so.")?;
    let plain = base
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b));
    (plain
        && (base.starts_with("libnvidia-") || base == "libEGL_nvidia" || base == "libGLX_nvidia")
        && !NOT_NEEDED.contains(&base)
        && !base.starts_with("libnvidia-pkcs11"))
    .then_some(base)
}

/// The short version number of the name other programs ask for.
fn alias_number(base: &str) -> &'static str {
    match base {
        "libEGL_nvidia" | "libGLX_nvidia" => "0",
        _ => "1",
    }
}

/// Copies a plain file (never a link: the package decides its names, not
/// where they lead) and returns its SHA-256.
fn take(from: &Path, to: &Path) -> Result<String, Fail> {
    let m = fs::symlink_metadata(from).map_err(io)?;
    if !m.is_file() || m.nlink() != 1 {
        return Err(io(format!("{} is not a plain file", from.display())));
    }
    fs::copy(from, to).map_err(io)?;
    fs::set_permissions(to, fs::Permissions::from_mode(0o644)).map_err(io)?;
    fs::File::open(to).and_then(|f| f.sync_all()).map_err(io)?;
    sha256_of(to).map_err(io)
}

/// The names in this folder are on the disk, also after a power cut.
fn sync_dir(at: &Path) -> Result<(), Fail> {
    fs::File::open(at).and_then(|d| d.sync_all()).map_err(io)
}

/// The Vulkan loader's note about the driver. `libEGL_nvidia` is the entry
/// for computers without X (NVIDIA's README, "Vulkan").
fn icd(lib: &Path, unpacked: &Path) -> String {
    let version = fs::read_to_string(unpacked.join("nvidia_icd.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["ICD"]["api_version"].as_str().map(str::to_string))
        .filter(|v| {
            !v.is_empty() && v.len() < 16 && v.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        })
        .unwrap_or_else(|| "1.4.0".into());
    serde_json::json!({
        "file_format_version": "1.0.0",
        "ICD": {"library_path": lib.join("libEGL_nvidia.so.0"), "api_version": version},
    })
    .to_string()
}

/// Puts the driver's parts from `unpacked` in place; the old driver goes
/// only when the new one is complete. Returns the list for
/// [`check_files`].
fn place_driver(unpacked: &Path, p: &Places) -> Result<String, Fail> {
    let new = p.dir.join("nvidia.new");
    match fs::remove_dir_all(&new) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io(e)),
        _ => {}
    }
    let lib = new.join("lib");
    fs::create_dir_all(&lib).map_err(io)?;
    let mut sums: BTreeMap<String, String> = BTreeMap::new();
    let mut bases = Vec::new();
    for e in fs::read_dir(unpacked).map_err(io)? {
        let e = e.map_err(io)?;
        let Ok(name) = e.file_name().into_string() else {
            continue;
        };
        let Some(base) = library(&name) else { continue };
        let sum = take(&e.path(), &lib.join(&name))?;
        sums.insert(format!("lib/{name}"), sum);
        bases.push(base.to_string());
    }
    if let Some(m) = MUST.iter().find(|m| !bases.iter().any(|b| b == *m)) {
        let _ = fs::remove_dir_all(&new);
        return Err(io(format!("{m} is missing in NVIDIA's package")));
    }
    // The names other programs ask for.
    for b in &bases {
        symlink(
            format!("{b}.so.{NVIDIA_DRIVER}"),
            lib.join(format!("{b}.so.{}", alias_number(b))),
        )
        .map_err(io)?;
    }
    let text = icd(&p.driver().join("lib"), unpacked);
    fs::write(new.join("icd.json"), &text)
        .and_then(|()| fs::File::open(new.join("icd.json"))?.sync_all())
        .map_err(io)?;
    sums.insert(
        "icd.json".into(),
        sha256::Hash::hash(text.as_bytes()).to_string(),
    );

    // The card's firmware, where the kernel looks (ADR 0042). The card
    // itself checks NVIDIA's signature on it.
    let fw = p.cards_firmware();
    fs::create_dir_all(&fw).map_err(io)?;
    for f in ["gsp_ga10x.bin", "gsp_tu10x.bin"] {
        take(&unpacked.join("firmware").join(f), &fw.join(f))?;
    }
    // The names too, before anything says that the driver is there.
    for d in [Some(lib.as_path()), Some(&new), Some(&fw), fw.parent()] {
        d.map_or(Ok(()), sync_dir)?;
    }
    let list: String = sums.iter().map(|(f, s)| format!("{s}  {f}\n")).collect();
    let _ = fs::remove_dir_all(p.driver());
    fs::rename(&new, p.driver()).map_err(io)?;
    sync_dir(&p.dir)?;
    if let Some(all) = p.cards_firmware().parent() {
        // Firmware of earlier versions.
        for e in fs::read_dir(all).into_iter().flatten().flatten() {
            if e.file_name() != NVIDIA_DRIVER {
                let _ = fs::remove_dir_all(e.path());
            }
        }
    }
    Ok(list)
}

/// The driver's files are the ones that were installed: `list` is kept in
/// the encrypted index, the files on an open partition. Nothing may be
/// missing, changed or added.
pub fn check_files(list: &str, p: &Places) -> Result<(), String> {
    let mut want: BTreeMap<&str, &str> = list
        .lines()
        .filter_map(|l| l.split_once("  "))
        .map(|(s, f)| (f, s))
        .collect();
    if want.is_empty() {
        return Err("no list of the driver's files".into());
    }
    let root = p.driver();
    // Every library on the list has its short name, and it leads to it.
    for f in want.keys() {
        let Some(base) = f.strip_prefix("lib/").and_then(library) else {
            continue;
        };
        let alias = root
            .join("lib")
            .join(format!("{base}.so.{}", alias_number(base)));
        let to = fs::read_link(&alias).map_err(|_| format!("{base}: its short name is missing"))?;
        if to.to_string_lossy() != format!("{base}.so.{NVIDIA_DRIVER}") {
            return Err(format!("{base}: its short name leads elsewhere"));
        }
    }
    for (sub, pre) in [(root.clone(), ""), (root.join("lib"), "lib/")] {
        for e in fs::read_dir(&sub).map_err(|e| format!("{}: {e}", sub.display()))? {
            let e = e.map_err(|e| e.to_string())?;
            let name = e.file_name().to_string_lossy().into_owned();
            let t = e.file_type().map_err(|e| e.to_string())?;
            if t.is_dir() && pre.is_empty() && name == "lib" {
                continue;
            }
            if t.is_symlink() {
                // Only our own: beside the file it stands for.
                let to = fs::read_link(e.path()).map_err(|e| e.to_string())?;
                let to = to.to_string_lossy();
                let ours = library(&to).is_some_and(|b| name.starts_with(&format!("{b}.so.")));
                if pre != "lib/" || !ours {
                    return Err(format!("{name}: a link that does not belong there"));
                }
                continue;
            }
            let rel = format!("{pre}{name}");
            let sum = want
                .remove(rel.as_str())
                .ok_or_else(|| format!("{rel}: does not belong there"))?;
            if !t.is_file() || sha256_of(&e.path()).map_err(|e| e.to_string())? != sum {
                return Err(format!("{rel}: changed"));
            }
        }
    }
    match want.keys().next() {
        Some(f) => Err(format!("{f}: missing")),
        None => Ok(()),
    }
}

fn free_room(at: &Path) -> Option<u64> {
    let o = Command::new("df")
        .args(["-B1", "--output=avail"])
        .arg(at)
        .output()
        .ok()?;
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .last()?
        .trim()
        .parse()
        .ok()
}

fn need_room(need: u64, free: Option<u64>) -> Result<(), Fail> {
    match free {
        Some(f) if f < need => Err(fail(
            "card.space",
            format!(
                "The driver needs {} MB of free room on ALP-OS's own disk, and {} MB are free. Running from the start stick there is not enough room: install ALP-OS on this computer first.",
                need / 1_000_000,
                f / 1_000_000
            ),
        )),
        _ => Ok(()),
    }
}

/// Saves the list of the driver that was put in place. The package goes when
/// it is of no more use (room for the model), or when it could not be
/// unpacked (it would only fail again). It stays when only the list could
/// not be saved: the next try needs no second download.
fn keep_driver(
    made: Result<String, Fail>,
    run: &Path,
    keep_list: &dyn Fn(&str) -> Result<(), Fail>,
) -> Result<(), Fail> {
    if let Ok(list) = &made {
        keep_list(list)?;
    }
    let _ = fs::remove_file(run);
    made.map(drop)
}

/// Installs what is missing for `card`. Everything is downloaded and
/// checked before the old files go. Safe to call again after a stop: what
/// is complete is not downloaded twice. `keep_list` gets the new list for
/// [`check_files`] before the driver counts as installed.
pub fn install(
    card: &Card,
    model: &Model,
    p: &Places,
    keep_list: &dyn Fn(&str) -> Result<(), Fail>,
    say: &mut dyn FnMut(Step),
) -> Result<(), Fail> {
    let mut kept = Kept::load(&p.dir);
    let work = p.work();
    fs::create_dir_all(&work).map_err(io)?;
    if card.needs == Needs::NvidiaDriver && kept.installed.as_deref() != Some(NVIDIA_DRIVER) {
        // An older driver does not go with this image's modules any more:
        // its room is needed for the new one.
        if kept.installed.is_some() {
            kept.installed = None;
            kept.save(&p.dir).map_err(io)?;
            let _ = fs::remove_dir_all(p.driver());
        }
        let size = |name| fs::metadata(work.join(name)).map_or(0, |m| m.len());
        let have = size("driver.part").max(size("driver.run"));
        need_room(DRIVER_ROOM.saturating_sub(have), free_room(&p.dir))?;
        let s = nvidia_package();
        say(Step::Driver(0, s.size));
        let run = work.join("driver.run");
        download(&s, &run, &mut |n| say(Step::Driver(n, s.size)))?;
        say(Step::Unpack);
        let made = unpack(&work).and_then(|out| place_driver(&out, p));
        let _ = fs::remove_dir_all(work.join("out"));
        keep_driver(made, &run, keep_list)?;
        kept.installed = Some(NVIDIA_DRIVER.into());
        kept.starts = 0;
        kept.set_aside = None;
        kept.proven = None;
        kept.check = None;
        kept.save(&p.dir).map_err(io)?;
    }
    let to = p.models().join(&model.dir).join(&model.file);
    if !is_right(&to, &model.source) {
        // One model at a time: an old one is of no use any more.
        let _ = fs::remove_dir_all(p.models());
        fs::create_dir_all(p.models().join(&model.dir)).map_err(io)?;
        let all = model.source.size;
        let part = work.join("model.part");
        // Also one that is complete and was not put in place yet.
        let have = [&part, &work.join("model.onnx")]
            .map(|f| fs::metadata(f).map_or(0, |m| m.len()))
            .into_iter()
            .fold(0, u64::max);
        need_room(
            (all.unwrap_or(model.source.max) + SPARE_ROOM).saturating_sub(have),
            free_room(&p.dir),
        )?;
        say(Step::Model(have, all));
        let got = work.join("model.onnx");
        download(&model.source, &got, &mut |n| say(Step::Model(n, all)))?;
        fs::set_permissions(&got, fs::Permissions::from_mode(0o644)).map_err(io)?;
        fs::File::open(&got)
            .and_then(|f| f.sync_all())
            .map_err(io)?;
        fs::rename(&got, &to).map_err(io)?;
        sync_dir(&p.models().join(&model.dir))?;
        sync_dir(&p.models())?;
    }
    say(Step::Finish);
    let _ = fs::remove_dir_all(&work);
    kept.model = Some(model.source.sha256.clone());
    kept.save(&p.dir).map_err(io)
}

/// Removes everything [`install`] put in place. The kernel driver stays
/// loaded until the next start.
pub fn remove(p: &Places) -> Result<(), Fail> {
    // First the note, so that a stop in the middle never leaves a driver
    // that is half there and loaded at the next start.
    let not_now = Kept::load(&p.dir).not_now;
    Kept {
        not_now,
        ..Kept::default()
    }
    .save(&p.dir)
    .map_err(io)?;
    for d in [
        p.driver(),
        p.dir.join("nvidia.new"),
        p.models(),
        p.work(),
        p.firmware.join("nvidia"),
    ] {
        match fs::remove_dir_all(&d) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io(e)),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::tests::card;

    fn places(tag: &str) -> Places {
        let d = std::env::temp_dir().join(format!("alp-gpu-inst-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Places {
            dir: d.join("gpu"),
            firmware: d.join("firmware"),
        }
    }

    fn end(p: &Places) {
        fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    /// A made-up package: names like NVIDIA's, nothing of NVIDIA's in it.
    fn unpacked(p: &Places) -> PathBuf {
        let o = p.dir.join(".work/out");
        fs::create_dir_all(o.join("firmware")).unwrap();
        for n in [
            "libEGL_nvidia",
            "libGLX_nvidia",
            "libnvidia-eglcore",
            "libnvidia-glsi",
            "libnvidia-tls",
            "libnvidia-gpucomp",
            "libnvidia-opencl",
            "libcuda",
        ] {
            fs::write(o.join(format!("{n}.so.{NVIDIA_DRIVER}")), n).unwrap();
        }
        fs::write(o.join("libEGL.so.1.1.0"), "x").unwrap();
        fs::write(o.join("nvidia-installer"), "x").unwrap();
        fs::write(
            o.join("nvidia_icd.json"),
            r#"{"ICD": {"library_path": "libGLX_nvidia.so.0", "api_version": "1.4.312"}}"#,
        )
        .unwrap();
        for f in ["gsp_ga10x.bin", "gsp_tu10x.bin"] {
            fs::write(o.join("firmware").join(f), f).unwrap();
        }
        o
    }

    #[test]
    fn the_package_is_pinned_and_from_nvidia() {
        let s = nvidia_package();
        assert!(s.url.starts_with("https://download.nvidia.com/"));
        assert!(s.url.contains(NVIDIA_DRIVER));
        assert_eq!(s.sha256.len(), 64);
        let lock = include_str!("../../../../image/gpu/driver.lock");
        for x in [NVIDIA_DRIVER, s.url.as_str(), s.sha256.as_str()] {
            assert!(lock.contains(x), "{x} is not in image/gpu/driver.lock");
        }
    }

    #[test]
    fn takes_only_what_is_needed() {
        let p = places("take");
        let o = unpacked(&p);
        let list = place_driver(&o, &p).unwrap();
        let lib = p.driver().join("lib");
        assert!(lib.join("libEGL_nvidia.so.0").exists());
        assert!(lib.join("libnvidia-gpucomp.so.1").exists());
        for no in [
            format!("libcuda.so.{NVIDIA_DRIVER}"),
            format!("libnvidia-opencl.so.{NVIDIA_DRIVER}"),
            "libEGL.so.1.1.0".into(),
            "nvidia-installer".into(),
        ] {
            assert!(!lib.join(&no).exists(), "{no}");
            assert!(!list.contains(&no));
        }
        let icd: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(p.driver().join("icd.json")).unwrap())
                .unwrap();
        assert_eq!(icd["ICD"]["api_version"], "1.4.312");
        assert!(
            icd["ICD"]["library_path"]
                .as_str()
                .unwrap()
                .ends_with("nvidia/lib/libEGL_nvidia.so.0")
        );
        let fw = p.firmware.join("nvidia").join(NVIDIA_DRIVER);
        assert!(fw.join("gsp_ga10x.bin").exists() && fw.join("gsp_tu10x.bin").exists());
        check_files(&list, &p).unwrap();
        end(&p);
    }

    #[test]
    fn a_package_without_a_needed_part_changes_nothing() {
        let p = places("missing");
        let o = unpacked(&p);
        place_driver(&o, &p).unwrap();
        fs::write(p.driver().join("lib/mark"), "old").unwrap();
        fs::remove_file(o.join(format!("libnvidia-glsi.so.{NVIDIA_DRIVER}"))).unwrap();
        assert!(place_driver(&o, &p).is_err());
        assert!(p.driver().join("lib/mark").exists());
        assert!(!p.dir.join("nvidia.new").exists());
        end(&p);
    }

    #[test]
    fn a_link_in_the_package_is_refused() {
        let p = places("link");
        let o = unpacked(&p);
        let f = o.join(format!("libnvidia-gpucomp.so.{NVIDIA_DRIVER}"));
        fs::remove_file(&f).unwrap();
        symlink("/etc/passwd", &f).unwrap();
        assert!(place_driver(&o, &p).is_err());
        end(&p);
    }

    #[test]
    fn changed_added_and_missing_files_are_seen() {
        let p = places("check");
        let o = unpacked(&p);
        let list = place_driver(&o, &p).unwrap();
        let lib = p.driver().join("lib");
        let f = lib.join(format!("libnvidia-tls.so.{NVIDIA_DRIVER}"));
        let again = || check_files(&list, &p);
        fs::write(&f, "other").unwrap();
        assert!(again().unwrap_err().contains("changed"));
        fs::remove_file(&f).unwrap();
        assert!(again().unwrap_err().contains("missing"));
        fs::write(&f, "libnvidia-tls").unwrap();
        again().unwrap();
        // A library the loader would find by its short name.
        fs::write(lib.join("libm.so.6"), "x").unwrap();
        assert!(again().unwrap_err().contains("does not belong"));
        fs::remove_file(lib.join("libm.so.6")).unwrap();
        symlink("/tmp/x.so", lib.join("libm.so.6")).unwrap();
        assert!(again().unwrap_err().contains("link"));
        fs::remove_file(lib.join("libm.so.6")).unwrap();
        // One of ours, led elsewhere.
        fs::remove_file(lib.join("libnvidia-tls.so.1")).unwrap();
        symlink("/tmp/x.so", lib.join("libnvidia-tls.so.1")).unwrap();
        assert!(again().is_err());
        assert!(check_files("", &p).is_err());
        // A short name that was taken away is seen, with every sum intact.
        fs::remove_file(lib.join("libnvidia-tls.so.1")).unwrap();
        assert!(again().unwrap_err().contains("short name"));
        end(&p);
    }

    #[test]
    fn names_that_are_not_ours_are_not_taken() {
        let v = NVIDIA_DRIVER;
        assert_eq!(
            library(&format!("libnvidia-eglcore.so.{v}")),
            Some("libnvidia-eglcore")
        );
        for n in [
            "libnvidia-eglcore.so.1".to_string(),
            "libnvidia-eglcore.so.575.1".into(),
            format!("libnvidia-../x.so.{v}"),
            format!("libcuda.so.{v}"),
            format!("libnvidia-encode.so.{v}"),
            format!("libnvidia-pkcs11-openssl3.so.{v}"),
        ] {
            assert_eq!(library(&n), None, "{n}");
        }
    }

    #[test]
    fn a_file_that_is_there_and_right_is_not_downloaded_again() {
        let p = places("right");
        fs::create_dir_all(&p.dir).unwrap();
        let f = p.dir.join("x");
        fs::write(&f, b"abc").unwrap();
        let s = Source {
            // Would fail at once if it were asked.
            url: "https://localhost:1/none".into(),
            size: Some(3),
            max: 10,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        };
        download(&s, &f, &mut |_| panic!("no download")).unwrap();
        assert!(!is_right(
            &f,
            &Source {
                size: Some(4),
                ..s.clone()
            }
        ));
        end(&p);
    }

    #[test]
    fn the_package_stays_only_when_its_list_was_not_saved() {
        let p = places("list");
        fs::create_dir_all(&p.dir).unwrap();
        let run = p.dir.join("driver.run");
        let no = || Fail::new("index.busy", "locked");
        let (good, bad) = (|_: &str| Ok(()), |_: &str| Err(no()));
        fs::write(&run, b"x").unwrap();
        assert!(keep_driver(Ok("list".into()), &run, &bad).is_err());
        assert!(run.exists());
        keep_driver(Ok("list".into()), &run, &good).unwrap();
        assert!(!run.exists());
        fs::write(&run, b"x").unwrap();
        assert!(keep_driver(Err(no()), &run, &good).is_err());
        assert!(!run.exists());
        end(&p);
    }

    #[test]
    fn a_finished_install_goes_on_without_the_network() {
        let p = places("again");
        let sum = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let model = Model {
            source: Source {
                url: "https://localhost:1/none".into(),
                size: Some(3),
                max: 3,
                sha256: sum.into(),
            },
            dir: "m".into(),
            file: "half.onnx".into(),
        };
        fs::create_dir_all(p.models().join("m")).unwrap();
        fs::write(p.models().join("m/half.onnx"), b"abc").unwrap();
        // AMD: the model is all it needs, and it is there.
        let mut steps = Vec::new();
        let no_list = |_: &str| panic!("no driver was installed");
        install(&card(Needs::Nothing), &model, &p, &no_list, &mut |s| {
            steps.push(s);
        })
        .unwrap();
        assert_eq!(steps, [Step::Finish]);
        let k = Kept::load(&p.dir);
        assert_eq!((k.installed, k.model.as_deref()), (None, Some(sum)));
        end(&p);
    }

    #[test]
    fn remove_leaves_only_the_not_now() {
        let p = places("remove");
        let o = unpacked(&p);
        place_driver(&o, &p).unwrap();
        Kept {
            installed: Some(NVIDIA_DRIVER.into()),
            not_now: Some("10de:2507".into()),
            proven: Some(NVIDIA_DRIVER.into()),
            ..Kept::default()
        }
        .save(&p.dir)
        .unwrap();
        remove(&p).unwrap();
        assert!(!p.driver().exists() && !p.firmware.join("nvidia").exists());
        let k = Kept::load(&p.dir);
        assert_eq!(
            k,
            Kept {
                not_now: Some("10de:2507".into()),
                ..Kept::default()
            }
        );
        // Nothing there: still fine.
        remove(&p).unwrap();
        end(&p);
    }

    #[test]
    fn too_little_room_says_how_much() {
        assert!(need_room(10, Some(10)).is_ok());
        assert!(need_room(10, None).is_ok());
        let e = need_room(1_600_000_000, Some(200_000_000)).unwrap_err();
        assert_eq!(e.key, "card.space");
        assert!(e.message.contains("1600 MB") && e.message.contains("200 MB"));
    }

    #[test]
    fn the_package_runs_without_network_or_rights() {
        let a = unpack_args(Path::new("/var/lib/alp/gpu/.work")).join(" ");
        for need in [
            "PrivateNetwork=yes",
            "CapabilityBoundingSet= ",
            "NoNewPrivileges=yes",
            "ProtectSystem=strict",
            "BindPaths=/var/lib/alp/gpu/.work:/unpack",
            "--extract-only",
            "RestrictAddressFamilies= ",
        ] {
            assert!(a.contains(need), "{need}");
        }
        // systemd-run refuses the whole unit for "=none" (QA 0.3.0 #1).
        assert!(!a.contains("=none"), "{a}");
    }
}
