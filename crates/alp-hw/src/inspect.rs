// SPDX-License-Identifier: AGPL-3.0-or-later
//! Hardware detection shared by the live hardware report (stream A), the
//! installer's hardware check (stream D) and `alpd` (stream rule 12).
//!
//! Read-only: everything comes from `/sys`, `/proc` and the udev database in
//! `/run/udev/data`. The roots are parameters so tests use a fake tree.
//! Disk serial numbers and network addresses are not collected: the report
//! is meant to be shared, and the checks do not need them.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::{DiskId, DiskInfo, DiskTransport, PartitionInfo};

pub mod archive_share;
pub mod best_option;
pub mod blockdev;
pub mod disk_rules;
pub mod in_use;

/// `SecureBoot` variable in the EFI global variable namespace (UEFI spec,
/// `EFI_GLOBAL_VARIABLE`), as named by efivarfs.
const SECURE_BOOT_VAR: &str = "SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c";
/// systemd-boot's Boot Loader Interface: the partition GUID of the EFI
/// system partition it started from (UTF-16 string). Vendor GUID as in
/// systemd's own variables (e.g. LoaderEntryOneShot-4a67b082-...).
const LOADER_DEVICE_VAR: &str = "LoaderDevicePartUUID-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f";

/// Where to read from. [`Roots::system`] is the running machine.
#[derive(Debug, Clone)]
pub struct Roots {
    pub sys: PathBuf,
    pub proc: PathBuf,
    pub udev_data: PathBuf,
    /// Device number (`st_dev`) of the root filesystem, to find the disk
    /// the system runs from.
    pub root_dev: Option<u64>,
}

impl Roots {
    pub fn system() -> Self {
        Self {
            sys: "/sys".into(),
            proc: "/proc".into(),
            udev_data: "/run/udev/data".into(),
            root_dev: fs::metadata("/").ok().map(|m| m.dev()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cpu {
    pub model: String,
    pub threads: u32,
    pub is_64bit: bool,
    /// x86-64-v2 (SSE4.2, POPCNT, ...): about 2009 or newer.
    pub x86_64_v2: bool,
    /// AVX2: about 2013 or newer; local photo-search models need it to
    /// run at a usable speed.
    pub avx2: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NicKind {
    Wired,
    Wireless,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nic {
    /// Interface name, or `chip <vendor>:<device>` for a PCI network chip
    /// that has no interface (no driver, or its firmware is missing).
    pub name: String,
    pub kind: NicKind,
    pub driver: String,
    pub usb: bool,
    /// False when the chip is present but no interface came up.
    pub working: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gpu {
    pub vendor: String,
    /// PCI `vendor:device`, e.g. `8086:5917`.
    pub pci_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HwReport {
    /// Maker and model from the firmware (DMI), for display.
    pub machine: String,
    pub cpu: Cpu,
    pub ram_bytes: u64,
    pub uefi: bool,
    /// `None` when the firmware does not say.
    pub secure_boot: Option<bool>,
    /// TPM major version (1 or 2), `None` when no TPM is visible.
    pub tpm_version: Option<u8>,
    pub disks: Vec<DiskInfo>,
    /// The root filesystem is read from another disk than the one the
    /// computer started from: the start stick is still in after the install
    /// (both carry the same root partitions). Remove it and restart.
    pub root_elsewhere: bool,
    /// Several connected disks fit the disk that started equally well (two
    /// copies of one stick, or a start that left no trace of its disk while
    /// two disks hold the running system). `is_system_disk` is then a guess:
    /// good enough to show, never to erase by.
    pub start_unclear: bool,
    /// The whole disk behind the root filesystem, when found. Usually the
    /// disk that started; with `root_elsewhere` it is the other one, and it
    /// is just as busy: never offered for eject or format (0.2.87 report).
    pub root_disk: Option<String>,
    pub nics: Vec<Nic>,
    pub gpus: Vec<Gpu>,
}

/// Inspect the machine. Missing information never fails the inspection; it
/// shows up as empty or `None` values.
pub fn inspect(roots: &Roots) -> HwReport {
    let root_disk = roots.root_dev.and_then(|d| system_disk(&roots.sys, d));
    let mut disks = disks(roots, root_disk.as_deref());
    // The disk the computer started from wins over the disk behind root:
    // after an install with the stick still in, both have the same root
    // partitions and udev may take either, but the state partition (keys,
    // records) must come from the disk that started.
    let with_part = |u: &str| -> Vec<String> {
        disks
            .iter()
            .filter(|d| {
                d.partitions
                    .iter()
                    .any(|p| p.partition_uuid.eq_ignore_ascii_case(u))
            })
            .map(|d| d.id.0.clone())
            .collect()
    };
    let fits = started_partuuid(roots).map_or_else(Vec::new, |u| with_part(&u));
    // Of several, the one behind root: it is in use for certain.
    let started = fits
        .iter()
        .find(|d| root_disk.as_ref() == Some(d))
        .or(fits.first())
        .cloned();
    let start_unclear = match fits.len() {
        0 => root_disk
            .as_deref()
            .is_some_and(|r| root_is_twice(&disks, r)),
        n => n > 1,
    };
    let root_elsewhere = matches!((&started, &root_disk), (Some(s), Some(r)) if s != r);
    if let Some(s) = &started {
        for d in &mut disks {
            d.is_system_disk = &d.id.0 == s;
        }
    }
    HwReport {
        machine: machine(&roots.sys),
        cpu: cpu(&roots.proc),
        ram_bytes: ram_from_dmi(&roots.sys).unwrap_or_else(|| ram_from_meminfo(&roots.proc)),
        uefi: roots.sys.join("firmware/efi").is_dir(),
        secure_boot: secure_boot(&roots.sys),
        tpm_version: read(&roots.sys.join("class/tpm/tpm0/tpm_version_major"))
            .and_then(|v| v.parse().ok()),
        disks,
        root_elsewhere,
        start_unclear,
        root_disk,
        nics: nics(&roots.sys),
        gpus: gpus(&roots.sys),
    }
}

fn read(path: &Path) -> Option<String> {
    let s = fs::read_to_string(path).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

fn link_name(path: &Path) -> Option<String> {
    Some(
        fs::read_link(path)
            .ok()?
            .file_name()?
            .to_string_lossy()
            .into_owned(),
    )
}

fn sorted_entries(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// Firmware placeholders that mean "not filled in by the maker".
fn is_placeholder(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    [
        "to be filled",
        "default string",
        "system product name",
        "not applicable",
        "none",
    ]
    .iter()
    .any(|p| l.contains(p))
}

fn machine(sys: &Path) -> String {
    let dmi = sys.join("class/dmi/id");
    let mut parts: Vec<String> = Vec::new();
    for f in ["sys_vendor", "product_name", "product_version"] {
        if let Some(v) = read(&dmi.join(f)).filter(|v| !is_placeholder(v)) {
            // Lenovo puts the marketing name in product_version.
            if !parts
                .iter()
                .any(|p| p.contains(&v) || v.contains(p.as_str()))
            {
                parts.push(v);
            }
        }
    }
    if parts.is_empty() {
        "Unknown computer".into()
    } else {
        parts.join(" ")
    }
}

fn cpu(proc: &Path) -> Cpu {
    let info = fs::read_to_string(proc.join("cpuinfo")).unwrap_or_default();
    let field = |line: &str, key: &str| -> Option<String> {
        let (k, v) = line.split_once(':')?;
        (k.trim() == key).then(|| v.trim().to_string())
    };
    let model = info
        .lines()
        .find_map(|l| field(l, "model name"))
        .unwrap_or_else(|| "Unknown".into());
    let threads = info
        .lines()
        .filter(|l| field(l, "processor").is_some())
        .count() as u32;
    let flags = info
        .lines()
        .find_map(|l| field(l, "flags"))
        .unwrap_or_default();
    let has = |f: &str| flags.split_whitespace().any(|x| x == f);
    Cpu {
        model: model.split_whitespace().collect::<Vec<_>>().join(" "),
        threads,
        is_64bit: has("lm"),
        x86_64_v2: [
            // `pni` is SSE3.
            "lm", "cx16", "lahf_lm", "pni", "popcnt", "sse4_1", "sse4_2", "ssse3",
        ]
        .iter()
        .all(|f| has(f)),
        avx2: has("avx2"),
    }
}

/// Installed memory from SMBIOS type 17 (memory device) records, which
/// counts what is fitted rather than what the kernel can use. Needs root.
/// `None` when one of them does not say: a part is not the whole.
fn ram_from_dmi(sys: &Path) -> Option<u64> {
    let dir = sys.join("firmware/dmi/entries");
    let mut total = 0u64;
    for name in sorted_entries(&dir).iter().filter(|n| n.starts_with("17-")) {
        let raw = fs::read(dir.join(name).join("raw")).ok()?;
        total += dmi17_size_bytes(&raw)?;
    }
    (total > 0).then_some(total)
}

/// Size of one SMBIOS type 17 record (SMBIOS spec 7.18: size word at
/// offset 0x0C, extended size dword at 0x1C); 0 is an empty slot, `None`
/// a size the firmware does not know.
fn dmi17_size_bytes(raw: &[u8]) -> Option<u64> {
    let size = u16::from_le_bytes([*raw.get(0x0C)?, *raw.get(0x0D)?]);
    match size {
        0xFFFF => None,
        0x7FFF => {
            let ext = u32::from_le_bytes(raw.get(0x1C..0x20)?.try_into().ok()?) & 0x7FFF_FFFF;
            Some(u64::from(ext) << 20)
        }
        s if s & 0x8000 != 0 => Some(u64::from(s & 0x7FFF) << 10),
        s => Some(u64::from(s) << 20),
    }
}

fn ram_from_meminfo(proc: &Path) -> u64 {
    let info = fs::read_to_string(proc.join("meminfo")).unwrap_or_default();
    info.lines()
        .find_map(|l| l.strip_prefix("MemTotal:"))
        .and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
        .map_or(0, |kib| kib * 1024)
}

fn secure_boot(sys: &Path) -> Option<bool> {
    // efivarfs: 4 attribute bytes, then the value.
    let raw = fs::read(sys.join("firmware/efi/efivars").join(SECURE_BOOT_VAR)).ok()?;
    match raw.get(4) {
        Some(0) => Some(false),
        Some(1) => Some(true),
        _ => None,
    }
}

/// GPT type of a root partition for x86-64 (Discoverable Partitions
/// Specification), as `disk_rules` knows it too.
const ROOT_TYPE: &str = "4f68bce3-e8cd-4db1-96e7-fbcaf984b709";

/// Another disk holds a root partition with the same partition UUID as one
/// on `root`: the installer copies the running system with its UUIDs.
fn root_is_twice(disks: &[DiskInfo], root: &str) -> bool {
    let roots_of = |d: &DiskInfo| -> Vec<String> {
        d.partitions
            .iter()
            .filter(|p| p.type_uuid.eq_ignore_ascii_case(ROOT_TYPE) && !p.partition_uuid.is_empty())
            .map(|p| p.partition_uuid.to_ascii_lowercase())
            .collect()
    };
    let Some(ours) = disks.iter().find(|d| d.id.0 == root).map(roots_of) else {
        return false;
    };
    disks
        .iter()
        .filter(|d| d.id.0 != root)
        .any(|d| roots_of(d).iter().any(|u| ours.contains(u)))
}

/// The EFI system partition the computer started from: the word `alp.esp=` on
/// the command line, else what systemd-boot says. The start menu's "older
/// Macs", "safe graphics" and "start errors" entries start the kernel without
/// systemd-boot; the image build and the installer write that word for the
/// disk the entry is on. It comes first: the variable may be from an earlier
/// start, and systemd-boot does not replace one that is there. The start
/// file's `alp-own-root` reads both in the same order (ADR 0088).
fn started_partuuid(roots: &Roots) -> Option<String> {
    let word = read(&roots.proc.join("cmdline")).and_then(|c| {
        c.split_whitespace()
            .filter_map(|w| w.strip_prefix("alp.esp="))
            .next_back()
            .filter(|u| u.len() == 36)
            .map(str::to_ascii_lowercase)
    });
    word.or_else(|| boot_partuuid(&roots.sys))
}

/// The word on the command line of every start menu entry that starts the
/// kernel itself: "older Macs", "safe graphics" and "start errors only"
/// (image/older-macs/add-entry.py, image/refind/add-menu.py).
pub const DIRECT_START: &str = r"initrd=\EFI\alp-os-mac\initrd";

/// Whether the system was started through one of those entries. They keep the
/// version the stick was written with; an update in place does not touch them.
pub fn direct_start(cmdline: &str) -> bool {
    cmdline.split_whitespace().any(|w| w == DIRECT_START)
}

/// `LoaderDevicePartUUID` in lower case, `None` without systemd-boot.
fn boot_partuuid(sys: &Path) -> Option<String> {
    let raw = fs::read(sys.join("firmware/efi/efivars").join(LOADER_DEVICE_VAR)).ok()?;
    let units: Vec<u16> = raw
        .get(4..)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .take_while(|u| *u != 0)
        .collect();
    let v = String::from_utf16(&units).ok()?.trim().to_ascii_lowercase();
    (v.len() == 36).then_some(v)
}

/// The whole disk behind the root filesystem: follow device-mapper slaves
/// (dm-verity) down to a partition, then take its parent disk.
fn system_disk(sys: &Path, dev: u64) -> Option<String> {
    let major = ((dev >> 8) & 0xfff) | ((dev >> 32) & !0xfff);
    let minor = (dev & 0xff) | ((dev >> 12) & !0xff);
    let mut node = fs::canonicalize(sys.join(format!("dev/block/{major}:{minor}"))).ok()?;
    for _ in 0..8 {
        if let Some(first) = sorted_entries(&node.join("slaves")).first() {
            node = fs::canonicalize(node.join("slaves").join(first)).ok()?;
        } else if node.join("partition").is_file() {
            return Some(node.parent()?.file_name()?.to_string_lossy().into_owned());
        } else {
            return Some(node.file_name()?.to_string_lossy().into_owned());
        }
    }
    None
}

/// Properties of a block device from the udev database (`E:KEY=value`).
fn udev_props(udev_data: &Path, dev_numbers: &str) -> Vec<(String, String)> {
    fs::read_to_string(udev_data.join(format!("b{dev_numbers}")))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.strip_prefix("E:")?.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn disks(roots: &Roots, system_disk: Option<&str>) -> Vec<DiskInfo> {
    let block = roots.sys.join("block");
    let mut out = Vec::new();
    for name in sorted_entries(&block) {
        let dir = block.join(&name);
        // Real disks have a device; loop, ram, zram and dm devices do not.
        // Neither do eMMC boot areas and CD drives count (as in the installer).
        if !dir.join("device").exists() || blockdev::not_a_disk(&name) {
            continue;
        }
        let path = fs::canonicalize(&dir)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let transport = if name.starts_with("nvme") {
            DiskTransport::Nvme
        } else if on_usb(&path) {
            DiskTransport::Usb
        } else if name.starts_with("vd") || path.contains("/virtio") {
            DiskTransport::Virtio
        } else if path.contains("/ata") {
            DiskTransport::Sata
        } else {
            DiskTransport::Other
        };
        let model = read(&dir.join("device/model"))
            .or_else(|| read(&dir.join("device/device/model")))
            .unwrap_or_else(|| "Unknown disk".into());
        let partitions = sorted_entries(&dir)
            .into_iter()
            .filter(|p| dir.join(p).join("partition").is_file())
            .map(|p| {
                let pdir = dir.join(&p);
                let props = udev_props(
                    &roots.udev_data,
                    &read(&pdir.join("dev")).unwrap_or_default(),
                );
                let get = |k: &str| {
                    props
                        .iter()
                        .find(|(key, _)| key == k)
                        .map(|(_, v)| v.clone())
                        .unwrap_or_default()
                };
                PartitionInfo {
                    name: p.clone(),
                    partition_uuid: get("ID_PART_ENTRY_UUID"),
                    type_uuid: get("ID_PART_ENTRY_TYPE").to_ascii_uppercase(),
                    label: get("ID_PART_ENTRY_NAME"),
                    size_bytes: sectors(&pdir),
                }
            })
            .collect();
        out.push(DiskInfo {
            id: DiskId(name.clone()),
            model: model.split_whitespace().collect::<Vec<_>>().join(" "),
            serial: None,
            size_bytes: sectors(&dir),
            transport,
            rotational: read(&dir.join("queue/rotational")).as_deref() == Some("1"),
            removable: read(&dir.join("removable")).as_deref() == Some("1"),
            is_system_disk: system_disk == Some(name.as_str()),
            partitions,
        });
    }
    out
}

/// Kernel names of the memory cards in the computer's own reader (`mmcblk1`).
/// Built-in eMMC has the same kind of name and is left out: the kernel's
/// `type` attribute of the card says `SD` or `SDcombo` for a card and `MMC`
/// for eMMC (`type_show` in drivers/mmc/core/bus.c, 6.12).
pub fn sd_cards(sys: &Path) -> Vec<String> {
    let block = sys.join("block");
    sorted_entries(&block)
        .into_iter()
        .filter(|n| n.starts_with("mmcblk"))
        .filter(|n| read(&block.join(n).join("device/type")).is_some_and(|t| t.starts_with("SD")))
        .collect()
}

/// Size from sysfs, which counts 512-byte sectors whatever the disk uses.
fn sectors(dir: &Path) -> u64 {
    read(&dir.join("size"))
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0)
        * 512
}

fn nics(sys: &Path) -> Vec<Nic> {
    let net = sys.join("class/net");
    let mut backing = Vec::new();
    let mut out: Vec<Nic> = sorted_entries(&net)
        .into_iter()
        .filter(|n| net.join(n).join("device").exists())
        .map(|name| {
            let dir = net.join(&name);
            let wireless = dir.join("wireless").exists() || dir.join("phy80211").exists();
            let path = fs::canonicalize(&dir)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            if let Ok(dev) = fs::canonicalize(dir.join("device")) {
                backing.push(dev);
            }
            Nic {
                kind: if wireless {
                    NicKind::Wireless
                } else {
                    NicKind::Wired
                },
                driver: link_name(&dir.join("device/driver")).unwrap_or_else(|| "no driver".into()),
                usb: on_usb(&path),
                working: true,
                name,
            }
        })
        .collect();
    // PCI network chips (class 0x02) without an interface: show them, so a
    // report names the chip whose driver or firmware is missing.
    let pci = sys.join("bus/pci/devices");
    for d in sorted_entries(&pci) {
        let dir = pci.join(&d);
        let Some(class) = read(&dir.join("class")).filter(|c| c.starts_with("0x02")) else {
            continue;
        };
        // The interface can belong to a child of the chip (virtio does).
        if fs::canonicalize(&dir).is_ok_and(|p| backing.iter().any(|b| b.starts_with(&p))) {
            continue;
        }
        let id = |f: &str| {
            read(&dir.join(f))
                .unwrap_or_default()
                .trim_start_matches("0x")
                .to_string()
        };
        out.push(Nic {
            name: format!("chip {}:{}", id("vendor"), id("device")),
            // 0x0280: "other network controller", which is how Wi-Fi chips report.
            kind: if class.starts_with("0x0280") {
                NicKind::Wireless
            } else {
                NicKind::Wired
            },
            driver: link_name(&dir.join("driver")).unwrap_or_else(|| "no driver".into()),
            usb: false,
            working: false,
        });
    }
    out
}

fn gpus(sys: &Path) -> Vec<Gpu> {
    let pci = sys.join("bus/pci/devices");
    sorted_entries(&pci)
        .into_iter()
        .filter(|d| read(&pci.join(d).join("class")).is_some_and(|c| c.starts_with("0x03")))
        .map(|d| {
            let id = |f: &str| {
                read(&pci.join(&d).join(f))
                    .unwrap_or_default()
                    .trim_start_matches("0x")
                    .to_string()
            };
            let (vendor, device) = (id("vendor"), id("device"));
            let name = match vendor.as_str() {
                "8086" => "Intel",
                "1002" => "AMD",
                "10de" => "NVIDIA",
                "1234" | "1af4" | "1b36" => "Virtual (QEMU)",
                "15ad" => "Virtual (VMware)",
                "80ee" => "Virtual (VirtualBox)",
                _ => "Other",
            };
            Gpu {
                vendor: name.into(),
                pci_id: format!("{vendor}:{device}"),
            }
        })
        .collect()
}

/// Outcome of one check, as shown to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    /// Works, with a limitation or something to know.
    Note,
    /// ALPArchive cannot run on this computer as it is.
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub item: &'static str,
    pub status: Status,
    pub value: String,
    /// Plain-language advice; empty when there is nothing to do.
    pub advice: String,
}

/// Minimums from the hardware profile (`profiles/*.toml`).
#[derive(Debug, Clone, Copy)]
pub struct Minimums {
    pub ram_bytes: u64,
    pub single_disk_bytes: u64,
}

/// Decimal gigabytes, as disk makers count.
pub fn gb(bytes: u64) -> String {
    let g = bytes as f64 / 1e9;
    if g >= 10.0 || (g - g.round()).abs() < 0.05 {
        format!("{g:.0} GB")
    } else {
        format!("{g:.1} GB")
    }
}

/// Memory size in binary gigabytes, as memory is sold.
pub fn ram_gb(bytes: u64) -> String {
    let g = bytes as f64 / f64::from(1u32 << 30);
    if (g - g.round()).abs() < 0.05 {
        format!("{g:.0} GB")
    } else {
        format!("{g:.1} GB")
    }
}

/// A disk that stays in the computer: not the stick ALP-OS runs from, not
/// removable, not on USB.
pub fn is_internal(d: &DiskInfo) -> bool {
    !d.is_system_disk && !d.removable && d.transport != DiskTransport::Usb
}

/// GPT type of the start stick's report drive ("Microsoft basic data", so
/// Windows gives it a drive letter; image/repart.d/30-live-report.conf).
const STICK_REPORT_TYPE: &str = "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7";

/// The ALP-OS start stick: its `ALP-REPORT` drive has the Windows-readable
/// type. An installed disk has an `ALP-REPORT` drive too (0.2.89), of the
/// Linux type (image/install-layout/system/48-report.conf), so the label
/// alone no longer tells them apart.
pub fn is_start_stick(d: &DiskInfo) -> bool {
    d.partitions
        .iter()
        .any(|p| p.label == "ALP-REPORT" && p.type_uuid.eq_ignore_ascii_case(STICK_REPORT_TYPE))
}

/// Turn the facts into the checks the user sees, in display order.
pub fn assess(r: &HwReport, min: Minimums) -> Vec<Check> {
    let check = |item, status, value: String, advice: &str| Check {
        item,
        status,
        value,
        advice: advice.into(),
    };
    let mut v = Vec::new();

    v.push(if r.cpu.is_64bit {
        check(
            "Processor",
            Status::Ok,
            format!("{} ({} threads)", r.cpu.model, r.cpu.threads),
            "",
        )
    } else {
        check(
            "Processor",
            Status::Fail,
            r.cpu.model.clone(),
            "ALPArchive needs a 64-bit processor.",
        )
    });

    v.push(if r.ram_bytes >= min.ram_bytes {
        check("Memory", Status::Ok, ram_gb(r.ram_bytes), "")
    } else {
        check(
            "Memory",
            Status::Fail,
            ram_gb(r.ram_bytes),
            &format!("ALPArchive needs at least {} of memory.", gb(min.ram_bytes)),
        )
    });

    v.push(if r.uefi {
        check("Startup (UEFI)", Status::Ok, "UEFI".into(), "")
    } else {
        check(
            "Startup (UEFI)",
            Status::Fail,
            "Legacy BIOS".into(),
            "Turn on UEFI in the BIOS settings.",
        )
    });

    v.push(match r.secure_boot {
        Some(false) => check("Secure Boot", Status::Ok, "Off".into(), ""),
        Some(true) => check(
            "Secure Boot",
            Status::Note,
            "On".into(),
            "Beta images are not signed yet; turn Secure Boot off for the beta.",
        ),
        // UEFI defines SecureBoot only on firmware that supports it.
        None if r.uefi => check("Secure Boot", Status::Ok, "Not available".into(), ""),
        None => check("Secure Boot", Status::Note, "Unknown".into(), ""),
    });

    v.push(match r.tpm_version {
        Some(2) => check("Security chip (TPM)", Status::Ok, "TPM 2.0".into(), ""),
        Some(n) => check("Security chip (TPM)", Status::Note, format!("TPM {n}.x"), "Not used. ALPArchive will keep its key in a key file instead."),
        None => check(
            "Security chip (TPM)",
            Status::Note,
            "Not found".into(),
            "ALPArchive will keep its key in a key file instead. The BIOS may call the chip TPM, PTT or fTPM.",
        ),
    });

    // Installed: the disk ALP-OS runs from is one of the computer's own.
    let installed_on = |d: &DiskInfo| {
        d.is_system_disk && !is_start_stick(d) && !d.removable && d.transport != DiskTransport::Usb
    };
    let internal: Vec<&DiskInfo> = r
        .disks
        .iter()
        .filter(|d| is_internal(d) || installed_on(d))
        .collect();
    let largest = internal.iter().map(|d| d.size_bytes).max();
    // Running from the start stick (Live): the photos may be kept on a USB
    // disk, so no or a small internal disk is no reason to stop (owner,
    // 0.2.92 test). An internal disk is only needed to install ALP-OS; the
    // install page says so itself where that is true.
    let live = r
        .disks
        .iter()
        .any(|d| d.is_system_disk && is_start_stick(d));
    v.push(match largest {
        _ if live && !matches!(largest, Some(b) if b >= min.single_disk_bytes) => check(
            "Storage",
            Status::Note,
            match largest {
                Some(b) => format!("Largest internal disk {}", gb(b)),
                None => "No internal disk found".into(),
            },
            "Your photos can be kept on a USB disk. Installing ALPArchive on this computer needs an internal disk.",
        ),
        Some(b) if b >= min.single_disk_bytes => check(
            "Storage",
            Status::Ok,
            format!(
                "{} internal disk{}, largest {}",
                internal.len(),
                if internal.len() == 1 { "" } else { "s" },
                gb(b)
            ),
            "",
        ),
        Some(b) => check(
            "Storage",
            Status::Fail,
            format!("Largest internal disk {}", gb(b)),
            &format!(
                "ALPArchive needs a disk of at least {}.",
                gb(min.single_disk_bytes)
            ),
        ),
        None => check(
            "Storage",
            Status::Fail,
            "No internal disk found".into(),
            "ALPArchive needs an internal disk for the archive.",
        ),
    });

    let wired: Vec<&Nic> = r
        .nics
        .iter()
        .filter(|n| n.kind == NicKind::Wired && n.working)
        .collect();
    let wifi = r.nics.iter().any(|n| n.kind == NicKind::Wireless);
    // Owner 2026-12-12 (real-computer test): Wi-Fi that works (its driver
    // brought an interface up) is a good network too, cable or not; the
    // note stays only when no network adapter works.
    let wifi_working: Vec<&Nic> = r
        .nics
        .iter()
        .filter(|n| n.kind == NicKind::Wireless && n.working)
        .collect();
    let names = |ns: &[&Nic]| {
        ns.iter()
            .map(|n| format!("{} ({})", n.name, n.driver))
            .collect::<Vec<_>>()
            .join(", ")
    };
    v.push(if wired.is_empty() && !wifi_working.is_empty() {
        check("Wired network", Status::Ok, names(&wifi_working), "")
    } else if wired.is_empty() {
        check(
            "Wired network",
            Status::Note,
            if wifi {
                "Wi-Fi only".into()
            } else {
                "None found".into()
            },
            "Use a USB-Ethernet adapter and a network cable.",
        )
    } else {
        check("Wired network", Status::Ok, names(&wired), "")
    });

    let g = r
        .gpus
        .iter()
        .map(|g| format!("{} {}", g.vendor, g.pci_id))
        .collect::<Vec<_>>()
        .join(", ");
    v.push(check(
        "Graphics",
        Status::Ok,
        if g.is_empty() { "None found".into() } else { g },
        "",
    ));
    v
}

/// The computer's own battery (laptops), from `class/power_supply`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Battery {
    /// Charge now, 0-100.
    pub percent: u8,
    /// Plugged in: charging, full, or held below full by the firmware.
    pub charging: bool,
    pub model: String,
    /// Full charge now against full charge when new, if the firmware says.
    pub health_percent: Option<u8>,
}

/// The first battery of the computer itself (type `Battery`, not a mouse's
/// or a phone's: scope `Device` is skipped), or `None` on a desktop.
pub fn battery(sys: &Path) -> Option<Battery> {
    let dir = sys.join("class/power_supply");
    sorted_entries(&dir).into_iter().find_map(|name| {
        let d = dir.join(&name);
        let kind = read(&d.join("type"));
        if kind.as_deref() != Some("Battery") && !name.starts_with("BAT") {
            return None;
        }
        if read(&d.join("scope")).as_deref() == Some("Device")
            || read(&d.join("present")).as_deref() == Some("0")
        {
            return None;
        }
        let num = |f: &str| read(&d.join(f)).and_then(|v| v.parse::<u64>().ok());
        let ratio = |a: Option<u64>, b: Option<u64>| match (a, b) {
            (Some(a), Some(b)) if b > 0 => u8::try_from((a * 100 / b).min(100)).ok(),
            _ => None,
        };
        let percent = num("capacity")
            .and_then(|c| u8::try_from(c.min(100)).ok())
            .or_else(|| ratio(num("energy_now"), num("energy_full")))
            .or_else(|| ratio(num("charge_now"), num("charge_full")))?;
        let status = read(&d.join("status")).unwrap_or_default();
        let health = ratio(num("energy_full"), num("energy_full_design"))
            .or_else(|| ratio(num("charge_full"), num("charge_full_design")));
        Some(Battery {
            percent,
            charging: matches!(status.as_str(), "Charging" | "Full" | "Not charging"),
            model: read(&d.join("model_name")).unwrap_or_default(),
            health_percent: health,
        })
    })
}

/// Is a sysfs device path below a USB bus? A whole `usb<N>` path segment
/// (the bus), not any text with "/usb" in it (review N2).
fn on_usb(path: &str) -> bool {
    path.split('/').any(|seg| {
        seg.strip_prefix("usb")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

#[cfg(test)]
mod tests {

    #[test]
    fn usb_needs_a_whole_bus_segment() {
        assert!(super::on_usb(
            "/sys/devices/pci0000:00/0000:00:14.0/usb2/2-1/2-1:1.0/host0/target0:0:0/0:0:0:0/block/sda"
        ));
        assert!(!super::on_usb(
            "/sys/devices/platform/usbfake-ctrl/ata1/host0/block/sda"
        ));
        assert!(!super::on_usb("/sys/devices/pci0000:00/usb/block/sdb"));
    }
    use super::*;

    struct Tree(PathBuf);
    impl Tree {
        fn new(tag: &str) -> Self {
            // Tests run in parallel and may build the same tree: a counter
            // keeps their directories apart.
            static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!("alp-hw-{tag}-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Tree(p)
        }
        fn file(&self, rel: &str, body: impl AsRef<[u8]>) {
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, body).unwrap();
        }
        fn link(&self, rel: &str, target: &str) {
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(target, p).unwrap();
        }
        fn roots(&self, root_dev: Option<u64>) -> Roots {
            Roots {
                sys: self.0.join("sys"),
                proc: self.0.join("proc"),
                udev_data: self.0.join("udev"),
                root_dev,
            }
        }
    }
    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn dmi17(size: u16, ext: u32) -> Vec<u8> {
        let mut raw = vec![0u8; 0x22];
        raw[0] = 17;
        raw[0x0C..0x0E].copy_from_slice(&size.to_le_bytes());
        raw[0x1C..0x20].copy_from_slice(&ext.to_le_bytes());
        raw
    }

    /// A laptop: NVMe disk, the USB stick ALP-OS runs from (behind
    /// dm-verity), wired and Wi-Fi network, TPM 2.0, Secure Boot off.
    fn laptop() -> Tree {
        let t = Tree::new("laptop");
        t.file("sys/class/dmi/id/sys_vendor", "LENOVO\n");
        t.file("sys/class/dmi/id/product_name", "20L5CTO1WW\n");
        t.file("sys/class/dmi/id/product_version", "ThinkPad T480\n");
        t.file("proc/cpuinfo", "processor\t: 0\nmodel name\t: Intel(R) Core(TM)  i5-8250U\nflags\t\t: fpu lm sse\n\nprocessor\t: 1\nmodel name\t: Intel(R) Core(TM)  i5-8250U\n");
        t.file("proc/meminfo", "MemTotal:        7990000 kB\n");
        t.file("sys/firmware/dmi/entries/17-0/raw", dmi17(8192, 0));
        t.file("sys/firmware/dmi/entries/17-1/raw", dmi17(0x7FFF, 8192));
        t.file("sys/firmware/dmi/entries/17-2/raw", dmi17(0, 0)); // empty slot
        t.file(
            &format!("sys/firmware/efi/efivars/{SECURE_BOOT_VAR}"),
            [6, 0, 0, 0, 0],
        );
        t.file("sys/class/tpm/tpm0/tpm_version_major", "2\n");
        // NVMe disk
        t.file("sys/devices/pci0/nvme/nvme0/nvme0n1/size", "1000215216\n");
        t.file("sys/devices/pci0/nvme/nvme0/nvme0n1/removable", "0\n");
        t.file(
            "sys/devices/pci0/nvme/nvme0/nvme0n1/queue/rotational",
            "0\n",
        );
        t.file(
            "sys/devices/pci0/nvme/nvme0/model",
            "Samsung SSD 970 EVO  \n",
        );
        t.link("sys/devices/pci0/nvme/nvme0/nvme0n1/device", "../../nvme0");
        t.link("sys/block/nvme0n1", "../devices/pci0/nvme/nvme0/nvme0n1");
        // USB stick sda with partitions sda1 (report) and sda2 (root data)
        let sda = "sys/devices/pci0/usb1/1-1/host0/target0/0:0:0:0/block/sda";
        t.file(&format!("{sda}/size"), "62521344\n");
        t.file(&format!("{sda}/removable"), "1\n");
        t.file(&format!("{sda}/device/model"), "Cruzer Blade\n");
        t.file(&format!("{sda}/sda1/partition"), "1\n");
        t.file(&format!("{sda}/sda1/size"), "131072\n");
        t.file(&format!("{sda}/sda1/dev"), "8:1\n");
        t.file(&format!("{sda}/sda2/partition"), "2\n");
        t.file(&format!("{sda}/sda2/dev"), "8:2\n");
        t.link(
            "sys/block/sda",
            &format!("../{}", sda.trim_start_matches("sys/")),
        );
        t.file("udev/b8:1", "E:ID_PART_ENTRY_UUID=aaaa\nE:ID_PART_ENTRY_TYPE=ebd0a0a2-b9e5-4433-87c0-68b6b72699c7\nE:ID_PART_ENTRY_NAME=ALP-REPORT\n");
        // dm-0 (verity root) with slave sda2; root_dev = 253:0
        t.file("sys/devices/virtual/block/dm-0/size", "1000\n");
        t.link(
            "sys/devices/virtual/block/dm-0/slaves/sda2",
            &format!("../../../../../../{sda}/sda2"),
        );
        t.link("sys/dev/block/253:0", "../../devices/virtual/block/dm-0");
        t.link("sys/block/dm-0", "../devices/virtual/block/dm-0");
        // network
        t.link("sys/class/net/lo", "../../devices/virtual/net/lo");
        t.file("sys/devices/virtual/net/lo/mtu", "65536\n");
        t.file("sys/devices/pci0/eth/net/enp0s31f6/mtu", "1500\n");
        t.link("sys/devices/pci0/eth/net/enp0s31f6/device", "../..");
        t.link(
            "sys/devices/pci0/eth/driver",
            "../../bus/pci/drivers/e1000e",
        );
        t.link(
            "sys/class/net/enp0s31f6",
            "../../devices/pci0/eth/net/enp0s31f6",
        );
        t.file("sys/devices/pci0/wifi/net/wlp3s0/wireless/x", "");
        t.link("sys/devices/pci0/wifi/net/wlp3s0/device", "../..");
        t.link("sys/class/net/wlp3s0", "../../devices/pci0/wifi/net/wlp3s0");
        // GPU
        t.file("sys/bus/pci/devices/0000:00:02.0/class", "0x030000\n");
        t.file("sys/bus/pci/devices/0000:00:02.0/vendor", "0x8086\n");
        t.file("sys/bus/pci/devices/0000:00:02.0/device", "0x5917\n");
        t.file("sys/bus/pci/devices/0000:00:1f.0/class", "0x060100\n");
        // Wi-Fi chip whose firmware is missing: no interface.
        t.file("sys/bus/pci/devices/0000:00:14.3/class", "0x028000\n");
        t.file("sys/bus/pci/devices/0000:00:14.3/vendor", "0x8086\n");
        t.file("sys/bus/pci/devices/0000:00:14.3/device", "0x51f0\n");
        t
    }

    const MIN: Minimums = Minimums {
        ram_bytes: 4_000_000_000,
        single_disk_bytes: 64_000_000_000,
    };

    /// Installed on the NVMe disk with the stick still in: the computer
    /// started from the NVMe disk's ESP, but root came from the stick.
    #[test]
    fn the_disk_that_started_wins_over_root() {
        let t = laptop();
        let nv = "sys/devices/pci0/nvme/nvme0/nvme0n1/nvme0n1p1";
        t.file(&format!("{nv}/partition"), "1\n");
        t.file(&format!("{nv}/dev"), "259:1\n");
        t.file(
            "udev/b259:1",
            "E:ID_PART_ENTRY_UUID=0f1e2d3c-4b5a-4978-8695-a4b3c2d1e0f9\nE:ID_PART_ENTRY_NAME=esp\n",
        );
        let mut var = vec![7u8, 0, 0, 0];
        for u in "0F1E2D3C-4B5A-4978-8695-A4B3C2D1E0F9\0".encode_utf16() {
            var.extend(u.to_le_bytes());
        }
        t.file(
            &format!("sys/firmware/efi/efivars/{LOADER_DEVICE_VAR}"),
            var,
        );
        let r = inspect(&t.roots(Some(253 << 8)));
        let system: Vec<_> = r
            .disks
            .iter()
            .filter(|d| d.is_system_disk)
            .map(|d| d.id.0.as_str())
            .collect();
        assert_eq!(system, ["nvme0n1"]);
        assert!(r.root_elsewhere);
        assert_eq!(
            r.root_disk.as_deref(),
            Some(r.disks[1].id.0.as_str()),
            "the disk behind root is named even when another one started"
        );
        // A variable that is not a partition GUID: root decides.
        let mut var = vec![7u8, 0, 0, 0];
        for u in "aaaa".encode_utf16() {
            var.extend(u.to_le_bytes());
        }
        t.file(
            &format!("sys/firmware/efi/efivars/{LOADER_DEVICE_VAR}"),
            var,
        );
        let r = inspect(&t.roots(Some(253 << 8)));
        assert!(r.disks[1].is_system_disk && !r.root_elsewhere);
    }

    /// The start menu's "older Macs", "safe graphics" and "start errors"
    /// entries leave no variable: their command line names the disk.
    #[test]
    fn a_start_without_the_variable_names_its_disk_on_the_command_line() {
        let t = laptop();
        let root = "0f1e2d3c-4b5a-4978-8695-000000000001";
        let nv = "sys/devices/pci0/nvme/nvme0/nvme0n1";
        for (n, dev, uuid, kind) in [
            (1, "259:1", "0f1e2d3c-4b5a-4978-8695-a4b3c2d1e0f9", "esp"),
            (2, "259:2", root, "root"),
        ] {
            t.file(&format!("{nv}/nvme0n1p{n}/partition"), format!("{n}\n"));
            t.file(&format!("{nv}/nvme0n1p{n}/dev"), format!("{dev}\n"));
            let kind = if kind == "root" { ROOT_TYPE } else { "x" };
            t.file(
                &format!("udev/b{dev}"),
                format!("E:ID_PART_ENTRY_UUID={uuid}\nE:ID_PART_ENTRY_TYPE={kind}\n"),
            );
        }
        let started = |r: &HwReport| -> Vec<String> {
            r.disks
                .iter()
                .filter(|d| d.is_system_disk)
                .map(|d| d.id.0.clone())
                .collect()
        };
        // The word names the internal disk; root came from the stick.
        t.file(
            "proc/cmdline",
            "quiet alp.esp=0F1E2D3C-4B5A-4978-8695-A4B3C2D1E0F9 initrd=x\n",
        );
        let r = inspect(&t.roots(Some(253 << 8)));
        assert_eq!(started(&r), ["nvme0n1"]);
        assert!(r.root_elsewhere && !r.start_unclear);
        // A variable from an earlier start does not overrule the word.
        let mut var = vec![7u8, 0, 0, 0];
        for u in "0F1E2D3C-4B5A-4978-8695-A4B3C2D1E0F0\0".encode_utf16() {
            var.extend(u.to_le_bytes());
        }
        let file = format!("sys/firmware/efi/efivars/{LOADER_DEVICE_VAR}");
        t.file(&file, var);
        assert_eq!(
            started_partuuid(&t.roots(None)).as_deref(),
            Some("0f1e2d3c-4b5a-4978-8695-a4b3c2d1e0f9")
        );
        t.file(&file, "");
        // No word, one disk with the running system: nothing to doubt.
        t.file("proc/cmdline", "quiet\n");
        let r = inspect(&t.roots(Some(253 << 8)));
        assert_eq!(started(&r), ["sda"]);
        assert!(!r.start_unclear);
        // No word and the same system on both: a guess, and said so.
        t.file(
            "udev/b8:1",
            format!("E:ID_PART_ENTRY_UUID={root}\nE:ID_PART_ENTRY_TYPE={ROOT_TYPE}\n"),
        );
        let r = inspect(&t.roots(Some(253 << 8)));
        assert!(r.start_unclear);
        // A broken word counts as none.
        t.file("proc/cmdline", "alp.esp=1234\n");
        assert!(inspect(&t.roots(Some(253 << 8))).start_unclear);
        // Two copies of one stick: the one in use, and said to be a guess.
        t.file("proc/cmdline", format!("alp.esp={root}\n"));
        let r = inspect(&t.roots(Some(253 << 8)));
        assert_eq!(started(&r), ["sda"]);
        assert!(r.start_unclear && !r.root_elsewhere);
    }

    #[test]
    fn emmc_is_told_from_a_memory_card() {
        let t = laptop();
        for (name, kind) in [("mmcblk0", "MMC\n"), ("mmcblk1", "SD\n"), ("mmcblk2", "")] {
            t.file(&format!("sys/block/{name}/device/type"), kind);
            t.file(&format!("sys/block/{name}/removable"), "0\n");
        }
        // Its boot area is a block device of its own, not a disk.
        t.file("sys/block/mmcblk0boot0/device/x", "");
        assert_eq!(sd_cards(&t.roots(None).sys), ["mmcblk1"]);
        let r = inspect(&t.roots(Some(253 << 8)));
        let mmc: Vec<_> = r
            .disks
            .iter()
            .filter(|d| d.id.0.starts_with("mmc"))
            .collect();
        assert_eq!(mmc.len(), 3, "no boot area");
        assert!(is_internal(mmc[0]));
    }

    #[test]
    fn inspects_a_laptop() {
        let t = laptop();
        let r = inspect(&t.roots(Some(253 << 8)));
        assert_eq!(r.machine, "LENOVO 20L5CTO1WW ThinkPad T480");
        assert_eq!(
            r.cpu,
            Cpu {
                model: "Intel(R) Core(TM) i5-8250U".into(),
                threads: 2,
                is_64bit: true,
                // The fixture lists only "fpu lm sse".
                x86_64_v2: false,
                avx2: false
            }
        );
        assert_eq!(
            r.ram_bytes,
            16 << 30,
            "DMI: 8 GiB + 8 GiB (extended size), empty slot ignored"
        );
        assert!(r.uefi);
        assert_eq!(r.secure_boot, Some(false));
        assert_eq!(r.tpm_version, Some(2));
        let names: Vec<_> = r.disks.iter().map(|d| d.id.0.as_str()).collect();
        assert_eq!(names, ["nvme0n1", "sda"], "dm-0 is not a disk");
        assert!(!r.root_elsewhere, "no boot loader variable: root decides");
        let nvme = &r.disks[0];
        assert_eq!(
            (nvme.transport, nvme.removable, nvme.is_system_disk),
            (DiskTransport::Nvme, false, false)
        );
        assert_eq!(nvme.model, "Samsung SSD 970 EVO");
        assert_eq!(nvme.size_bytes, 1000215216 * 512);
        let stick = &r.disks[1];
        assert_eq!(
            (stick.transport, stick.is_system_disk),
            (DiskTransport::Usb, true)
        );
        assert_eq!(stick.partitions[0].label, "ALP-REPORT");
        assert_eq!(
            stick.partitions[0].type_uuid,
            "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7"
        );
        assert_eq!(stick.partitions[0].size_bytes, 64 << 20);
        assert!(is_start_stick(stick));
        assert!(!is_start_stick(nvme));
        // An installed disk's report drive (Linux type) is no stick.
        let mut installed = stick.clone();
        installed.partitions[0].type_uuid = "0FC63DAF-8483-4772-8E79-3D69D8477DE4".into();
        assert!(!is_start_stick(&installed));
        assert_eq!(
            r.nics,
            [
                Nic {
                    name: "enp0s31f6".into(),
                    kind: NicKind::Wired,
                    driver: "e1000e".into(),
                    usb: false,
                    working: true
                },
                Nic {
                    name: "wlp3s0".into(),
                    kind: NicKind::Wireless,
                    driver: "no driver".into(),
                    usb: false,
                    working: true
                },
                Nic {
                    name: "chip 8086:51f0".into(),
                    kind: NicKind::Wireless,
                    driver: "no driver".into(),
                    usb: false,
                    working: false
                },
            ]
        );
        assert_eq!(
            r.gpus,
            [Gpu {
                vendor: "Intel".into(),
                pci_id: "8086:5917".into()
            }]
        );

        let checks = assess(&r, MIN);
        assert!(checks.iter().all(|c| c.status == Status::Ok), "{checks:#?}");
        assert_eq!(checks[5].value, "1 internal disk, largest 512 GB");
    }

    /// Owner 0.2.92 test: on the start stick, a computer without an
    /// internal disk is fine (photos go on a USB disk); an installed system
    /// still needs one.
    #[test]
    fn storage_check_on_the_stick_does_not_need_an_internal_disk() {
        let t = Tree::new("stick-only");
        t.file("proc/meminfo", "MemTotal: 8000000 kB\n");
        let mut r = inspect(&t.roots(None));
        let disk = |name: &str, usb: bool, system: bool, report: Option<&str>| DiskInfo {
            id: DiskId(name.into()),
            model: "X".into(),
            serial: None,
            size_bytes: 512 << 30,
            transport: if usb {
                DiskTransport::Usb
            } else {
                DiskTransport::Sata
            },
            rotational: false,
            removable: false,
            is_system_disk: system,
            partitions: report
                .map(|ty| {
                    vec![PartitionInfo {
                        name: format!("{name}1"),
                        partition_uuid: String::new(),
                        type_uuid: ty.into(),
                        label: "ALP-REPORT".into(),
                        size_bytes: 64 << 20,
                    }]
                })
                .unwrap_or_default(),
        };
        let stick = "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7";
        let status = |r: &HwReport| {
            let c = assess(r, MIN)
                .into_iter()
                .find(|c| c.item == "Storage")
                .unwrap();
            (c.status, c.value)
        };
        // Stick plus a USB disk, no internal disk: not a failure.
        r.disks = vec![
            disk("sda", true, true, Some(stick)),
            disk("sdb", true, false, None),
        ];
        assert_eq!(
            status(&r),
            (Status::Note, "No internal disk found".to_string())
        );
        // The same without the stick (an installed system): still a failure.
        r.disks = vec![disk("sdb", true, false, None)];
        assert_eq!(status(&r).0, Status::Fail);
        // Stick and a big internal disk: fine as before.
        r.disks = vec![
            disk("sda", true, true, Some(stick)),
            disk("sdc", false, false, None),
        ];
        assert_eq!(status(&r).0, Status::Ok);
    }

    #[test]
    fn processor_levels_come_from_the_flags() {
        let t = Tree::new("levels");
        t.file(
            "proc/cpuinfo",
            "processor : 0\nflags : fpu lm cx16 lahf_lm pni popcnt sse4_1 sse4_2 ssse3 avx2\n",
        );
        let c = inspect(&t.roots(None)).cpu;
        assert!(c.is_64bit && c.x86_64_v2 && c.avx2);
        let t = Tree::new("levels-old");
        t.file(
            "proc/cpuinfo",
            "processor : 0\nflags : fpu lm cx16 lahf_lm ssse3\n",
        );
        let c = inspect(&t.roots(None)).cpu;
        assert!(c.is_64bit && !c.x86_64_v2 && !c.avx2);
    }

    #[test]
    fn weak_machine_fails_with_advice() {
        let t = Tree::new("weak");
        t.file(
            "proc/cpuinfo",
            "processor : 0\nmodel name : Old CPU\nflags : fpu\n",
        );
        t.file("proc/meminfo", "MemTotal: 2000000 kB\n");
        let r = inspect(&t.roots(None));
        assert_eq!(r.machine, "Unknown computer");
        assert_eq!(r.ram_bytes, 2_048_000_000, "falls back to MemTotal");
        let checks = assess(&r, MIN);
        let status = |item: &str| checks.iter().find(|c| c.item == item).unwrap().status;
        for item in ["Processor", "Memory", "Startup (UEFI)", "Storage"] {
            assert_eq!(status(item), Status::Fail, "{item}");
        }
        for item in ["Secure Boot", "Security chip (TPM)", "Wired network"] {
            assert_eq!(status(item), Status::Note, "{item}");
        }
        assert!(
            checks
                .iter()
                .filter(|c| c.status == Status::Fail)
                .all(|c| !c.advice.is_empty())
        );
        let memory = checks.iter().find(|c| c.item == "Memory").unwrap();
        assert_eq!(memory.advice, "ALPArchive needs at least 4 GB of memory.");
    }

    #[test]
    fn working_wifi_is_a_good_network_without_a_cable() {
        let t = Tree::new("wifi-only");
        t.file("proc/meminfo", "MemTotal: 8000000 kB\n");
        let mut r = inspect(&t.roots(None));
        let nic = |working| Nic {
            name: "wlan0".into(),
            kind: NicKind::Wireless,
            driver: "b43".into(),
            usb: false,
            working,
        };
        let net = |r: &HwReport| {
            assess(r, MIN)
                .into_iter()
                .find(|c| c.item == "Wired network")
                .unwrap()
                .status
        };
        r.nics = vec![nic(true)];
        assert_eq!(net(&r), Status::Ok);
        // The chip is there but no driver brought it up: still the note.
        r.nics = vec![nic(false)];
        assert_eq!(net(&r), Status::Note);
    }

    #[test]
    fn dmi17_sizes() {
        assert_eq!(dmi17_size_bytes(&dmi17(4096, 0)), Some(4 << 30));
        assert_eq!(dmi17_size_bytes(&dmi17(0x8000 | 512, 0)), Some(512 << 10));
        assert_eq!(dmi17_size_bytes(&dmi17(0x7FFF, 65536)), Some(64 << 30));
        assert_eq!(dmi17_size_bytes(&dmi17(0xFFFF, 0)), None);
        assert_eq!(dmi17_size_bytes(&[17, 0]), None, "short record");
    }

    #[test]
    fn sizes_read_like_the_label() {
        assert_eq!(gb(512_110_190_592), "512 GB");
        assert_eq!(gb(8_000_000_000), "8 GB");
        assert_eq!(gb(2_500_000_000), "2.5 GB");
        assert_eq!(ram_gb(16 << 30), "16 GB");
        assert_eq!(ram_gb(3_900_000_000), "3.6 GB");
    }

    #[test]
    fn battery_of_a_laptop_and_none_on_a_desktop() {
        let t = Tree::new("bat");
        assert_eq!(battery(&t.roots(None).sys), None);
        t.file("sys/class/power_supply/AC/type", "Mains\n");
        t.file("sys/class/power_supply/AC/online", "1\n");
        // A wireless mouse's battery is not the computer's.
        t.file("sys/class/power_supply/hidpp_battery_0/type", "Battery\n");
        t.file("sys/class/power_supply/hidpp_battery_0/scope", "Device\n");
        t.file("sys/class/power_supply/hidpp_battery_0/capacity", "40\n");
        assert_eq!(battery(&t.roots(None).sys), None);
        t.file("sys/class/power_supply/BAT0/type", "Battery\n");
        t.file("sys/class/power_supply/BAT0/status", "Discharging\n");
        t.file("sys/class/power_supply/BAT0/capacity", "87\n");
        t.file("sys/class/power_supply/BAT0/model_name", "L20M4PC1\n");
        t.file("sys/class/power_supply/BAT0/energy_full", "45600000\n");
        t.file(
            "sys/class/power_supply/BAT0/energy_full_design",
            "50000000\n",
        );
        assert_eq!(
            battery(&t.roots(None).sys),
            Some(Battery {
                percent: 87,
                charging: false,
                model: "L20M4PC1".into(),
                health_percent: Some(91),
            })
        );
        // No `capacity`: computed from charge_now/charge_full.
        t.file("sys/class/power_supply/BAT0/capacity", "");
        t.file("sys/class/power_supply/BAT0/status", "Charging\n");
        t.file("sys/class/power_supply/BAT0/charge_now", "1500\n");
        t.file("sys/class/power_supply/BAT0/charge_full", "3000\n");
        let b = battery(&t.roots(None).sys).unwrap();
        assert_eq!((b.percent, b.charging), (50, true));
    }
}
